//! `uiharness` — drive a `--harness` suite instance from the command line.
//!
//! Enough of a front end to send a verb, read a region's rectangle and take a
//! picture, which is what Task 4 of the harness plan needs and what the script
//! runner (Task 6) will build on.
//!
//! ```text
//! uiharness --config <sandbox> ping
//! uiharness --config <sandbox> call drag '{"from":"A1","to":"C5"}'
//! uiharness --config <sandbox> rect cell:A1:C5
//! uiharness --config <sandbox> shot grid --run out/runs/1 --test drag-select
//! uiharness --config <sandbox> assert border A1:C5 solid
//! uiharness run cases/drag-select.uit
//! ```
//!
//! `run` is the one command that does not need an instance already up: it
//! starts its own in a throwaway config root, runs the script against it, and
//! stops it again. Every other command attaches to one that is already there,
//! which is what makes them useful for working a case out by hand before
//! writing it down.
//!
//! `--config` is the sandbox the instance was started with
//! (`DOCXY_CONFIG_DIR`); the control directory is derived from it exactly as
//! the app derives it, so the two cannot end up looking in different places.
//! It defaults to `DOCXY_CONFIG_DIR` in this process's own environment.

use ctlcore::json::Json;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use uiharness::probe::ProbeOpts;
use uiharness::{BorderExpect, Driver, Run, control_dir, judge_border, parse_border};

const USAGE: &str = "\
uiharness — drive a suite instance started with --harness

usage:
  uiharness [--config DIR | --ctl DIR] [--instance NAME] [--desktop NAME] <command>

commands:
  run SCRIPT...                 launch a sandboxed instance per script file and run it
  ping                          check the connection and print the instance
  call VERB [JSON]              send any verb, print its reply
  rect REGION                   print a region's desktop rectangle
  shot REGION                   capture a region to a PNG
  window                        capture the whole window to a PNG
  assert EXPECTATION...         capture a region and check what was drawn

expectations:
  border A1:C5 solid            every edge of the range, unbroken
  border A1:D5 dashed teal      every edge dashed, in the brand teal
  border A1 top solid teal      one named edge
  no border B7                  nothing along any edge

options for shot/window:
  --run DIR                     the run's output directory (default: ./uiharness-runs)
  --test NAME                   the test the capture belongs to (default: adhoc)
  --out FILE                    write here instead of under the run directory

options for run:
  --suite EXE                   the built suite to drive (default: $UIHARNESS_SUITE,
                                else target/release then target/debug)
  --sandbox DIR                 the throwaway config root, one script file only
                                (a multi-file run gives every file its own
                                sandbox; default <run>/sandbox-<pid>-<timestamp>-<n>,
                                retained)
  --keep                        leave the last file's instance running after the
                                run (earlier files' instances always shut down;
                                run a failing file alone with --keep to inspect it)
  --desktop NAME                start the suite on a separate Win32 desktop (never shown)
  --term-bin DIR                where a terminal script's editor (docxy, xlsxy, yppxy)
                                is built (default: the directory uiharness runs from)

A script whose first line is `terminal <docxy|xlsxy|yppxy> [args...]` drives
that terminal editor in a pseudo-terminal instead of the suite: each `open`
starts it on the file, and real-key, real-type and pointer-click write real
key and mouse bytes into its terminal (#1204). A suite script may start with
`plugin <name>` lines: each format plugin named (yppx_fixture, the test
fixture) is copied from beside uiharness into the sandbox's docxy/plugins
before the suite starts; `ext-plugin <name>` lines copy each extension
plugin named (docxy_ext_fixture) from beside the suite into the folder every
launch points DOCXY_EXT_PLUGIN_DIR at (#2330). An `ext fixture` line has its Mail tabs drawn by
the suite's test extension, an embedded document view (#1873); `ext fixture
ribbon` has it describe its ribbon to the suite (#1870).
An `os <windows|linux|macos>...` line runs the script only there; elsewhere
`run` reports it skipped without launching anything (#2195). On Windows,
`native-dialog cancel` and `native-dialog open PATH` answer the suite's
native dialog from outside it, and `window click REGION` posts a left click
to its window as window messages (#2195).

regions:
  window  title-tabs  tab-prev  tab-next  tab-more  tab-more-item:0
  tab-chip:0
  grid  chart-panel  cell:B3  cell:A1:C5  chart:0  picture:0  gantt  bar:3
  project-hbar-table  project-hbar-chart  project-vbar  project-timeline
  project-split  gallery  ribbon  ribbon-flyout  ribbon-group:0
  ribbon-launch:Number  gallery-more:fixture.wide  filter-button:B
  ext-doc-view  ext-doc-link:0  ext-doc-link:0:left  ext-doc-word:Alpha:start
";

fn main() -> ExitCode {
    let a = match parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("uiharness: {e}");
            return ExitCode::FAILURE;
        }
    };
    if a.help {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run(a) {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("uiharness: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The command line, as parsed.
struct Args {
    config: Option<PathBuf>,
    ctl: Option<PathBuf>,
    instance: Option<String>,
    desktop: Option<String>,
    run_dir: PathBuf,
    test: String,
    out: Option<PathBuf>,
    suite: Option<PathBuf>,
    sandbox: Option<PathBuf>,
    term_bin: Option<PathBuf>,
    keep: bool,
    help: bool,
    rest: Vec<String>,
}

fn parse() -> Result<Args, String> {
    parse_from(std::env::args().skip(1))
}

fn parse_from<I>(args: I) -> Result<Args, String>
where
    I: IntoIterator<Item = String>,
{
    let mut a = Args {
        config: std::env::var_os("DOCXY_CONFIG_DIR").map(PathBuf::from),
        ctl: None,
        instance: None,
        desktop: None,
        run_dir: PathBuf::from("uiharness-runs"),
        test: "adhoc".to_string(),
        out: None,
        suite: None,
        sandbox: None,
        term_bin: None,
        keep: false,
        help: false,
        rest: Vec::new(),
    };
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let mut value = |flag: &str| -> Result<String, String> {
            it.next()
                .ok_or_else(|| format!("{flag} needs a value\n\n{USAGE}"))
        };
        match arg.as_str() {
            "--config" => a.config = Some(PathBuf::from(value("--config")?)),
            "--ctl" => a.ctl = Some(PathBuf::from(value("--ctl")?)),
            "--instance" => a.instance = Some(value("--instance")?),
            "--desktop" => a.desktop = Some(value("--desktop")?),
            "--run" => a.run_dir = PathBuf::from(value("--run")?),
            "--test" => a.test = value("--test")?,
            "--out" => a.out = Some(PathBuf::from(value("--out")?)),
            "--suite" => a.suite = Some(PathBuf::from(value("--suite")?)),
            "--sandbox" => a.sandbox = Some(PathBuf::from(value("--sandbox")?)),
            "--term-bin" => a.term_bin = Some(PathBuf::from(value("--term-bin")?)),
            "--keep" => a.keep = true,
            "-h" | "--help" => a.help = true,
            other if other.starts_with("--") => {
                return Err(format!("unknown option '{other}'\n\n{USAGE}"));
            }
            other => a.rest.push(other.to_string()),
        }
    }
    Ok(a)
}

#[derive(Debug)]
enum Command {
    Ping,
    Call { verb: String, args: Json },
    Rect(String),
    Shot(String),
    Assert(BorderExpect),
}

fn command(a: &Args) -> Result<Command, String> {
    let cmd = a.rest.first().map(String::as_str).unwrap_or("");
    match cmd {
        "" => Err(USAGE.to_string()),
        "ping" if a.rest.len() == 1 => Ok(Command::Ping),
        "ping" => Err(format!("ping takes no arguments\n\n{USAGE}")),
        "call" => {
            let verb = a
                .rest
                .get(1)
                .ok_or_else(|| format!("call needs a verb\n\n{USAGE}"))?
                .clone();
            if a.rest.len() > 3 {
                return Err(format!("call takes one JSON argument at most\n\n{USAGE}"));
            }
            let args = match a.rest.get(2) {
                Some(text) => {
                    Json::parse(text).map_err(|e| format!("'{text}' is not JSON: {e}"))?
                }
                None => Json::Obj(Vec::new()),
            };
            Ok(Command::Call { verb, args })
        }
        "rect" => match a.rest.as_slice() {
            [_, region] => Ok(Command::Rect(region.clone())),
            [_] => Err(format!("rect needs a region\n\n{USAGE}")),
            _ => Err(format!("rect takes exactly one region\n\n{USAGE}")),
        },
        "shot" => match a.rest.as_slice() {
            [_, region] => Ok(Command::Shot(region.clone())),
            [_] => Err(format!("shot needs a region\n\n{USAGE}")),
            _ => Err(format!("shot takes exactly one region\n\n{USAGE}")),
        },
        "window" if a.rest.len() == 1 => Ok(Command::Shot("window".to_string())),
        "window" => Err(format!("window takes no arguments\n\n{USAGE}")),
        "assert" => Ok(Command::Assert(parse_border(&a.rest[1..].join(" "))?)),
        other => Err(format!("unknown command '{other}'\n\n{USAGE}")),
    }
}

fn run(a: Args) -> Result<String, String> {
    // `run` starts its own instance, so it is answered before the code that
    // insists on being told where an existing one is.
    if a.rest.first().map(String::as_str) == Some("run") {
        return run_scripts(&a);
    }
    // Reject typos and missing arguments before a connection attempt. With no
    // live instance the latter may legitimately wait 20 seconds, but a command
    // that cannot be executed should fail locally and immediately.
    let command = command(&a)?;
    // A kept instance from `run --desktop --keep` lives on that desktop:
    // attach this thread before anything that enumerates windows or captures,
    // so `shot`/`window`/`assert` find it. `ping`/`call` only use the control
    // socket, and attaching costs them nothing.
    let _desk = match &a.desktop {
        Some(name) => {
            let d = uiharness::desktop::Desktop::create(name)?;
            d.attach_current_thread()?;
            Some(d)
        }
        None => None,
    };
    let ctl = match (&a.ctl, &a.config) {
        (Some(d), _) => d.clone(),
        (None, Some(c)) => control_dir(c),
        (None, None) => {
            return Err(format!(
                "no sandbox given: pass --config <dir> (the DOCXY_CONFIG_DIR the \
                 instance was started with) or --ctl <dir>\n\n{USAGE}"
            ));
        }
    };
    let d = Driver::connect(&ctl, a.instance.as_deref())?;

    match command {
        Command::Ping => Ok(d.call("ping", Json::Obj(Vec::new()))?.to_string()),

        Command::Call { verb, args } => Ok(d.call(&verb, args)?.to_string()),

        Command::Rect(region) => {
            let r = d.settle(&region)?;
            Ok(format!(
                "{region}: {}x{} at ({},{})  scale {}  frame {}",
                r.rect.w, r.rect.h, r.rect.x, r.rect.y, r.scale, r.frame
            ))
        }

        Command::Shot(region) => {
            let s = d.shot(&region)?;
            let path = save(&a, &region, &s.image)?;
            Ok(format!(
                "{region}: {}x{} -> {}  (via {}){}",
                s.image.w,
                s.image.h,
                path.display(),
                s.capture.how,
                if s.clipped.any() {
                    "  [clipped: the region runs off the window]"
                } else {
                    ""
                }
            ))
        }

        // Take the picture and read it. The expectation names the region, so
        // the crop that is checked and the PNG that is filed are the same
        // pixels: those of the steady shot the verdict was made on (#1783).
        Command::Assert(exp) => {
            let judged = judge_border(&exp, ProbeOpts::default(), || d.shot(&exp.region))?;
            let (s, check) = (&judged.shot, &judged.check);
            let path = save(&a, &exp.region, &s.image)?;
            let mut report = check.report(Some(&path));
            report.push_str(&format!(
                "  capture:  {}x{} via {}{}\n",
                s.image.w,
                s.image.h,
                s.capture.how,
                if check.passed() {
                    String::new()
                } else {
                    judged.polling()
                }
            ));
            // A failed expectation is a failed process: `Err` here is what puts
            // the report on stderr and a non-zero code on the exit.
            if check.passed() {
                Ok(report)
            } else {
                Err(report)
            }
        }
    }
}

/// Run one or more script files, one instance per script file.
///
/// Every file gets the fresh instance scripts/ui-linux-sweep.py runs each
/// script under, so no file inherits another file's tabs or view state —
/// cases within one file still share an instance on purpose (runner.rs
/// `run_script`), and a case that needs exact tab counts relies on its file
/// starting clean (see user-name-no-document.uit).
///
/// The scripts are parsed — all of them, in fact — before the first app is
/// launched, so a typo costs milliseconds rather than a cold start. That
/// ordering is the point of [`uiharness::script`] being pure.
fn run_scripts(a: &Args) -> Result<String, String> {
    let paths = &a.rest[1..];
    if paths.is_empty() {
        return Err(format!("run needs a script file\n\n{USAGE}"));
    }
    let mut scripts = Vec::new();
    for p in paths {
        let path = PathBuf::from(p);
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let script =
            uiharness::parse_script(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let base = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        scripts.push((path, base, script));
    }

    // A script whose `os` line leaves this system out is skipped before
    // anything is looked for or launched, and counts neither passed nor
    // failed (#2195).
    let mut skipped = String::new();
    scripts.retain(|(path, _, script)| {
        let here = script.runs_on(uiharness::script::this_os());
        if !here {
            let names = script.os.as_deref().unwrap_or_default().join(" ");
            skipped.push_str(&format!("{}: skipped (os {names})\n", path.display()));
        }
        here
    });
    if scripts.is_empty() {
        return Ok(skipped);
    }

    if let Some(clash) = uiharness::script::duplicate_case(
        &scripts
            .iter()
            .map(|(p, _, s)| (p.display().to_string(), s))
            .collect::<Vec<_>>(),
    ) {
        return Err(clash);
    }

    // A caller-named sandbox is ONE config root, and the app restores the
    // session persisted in it at launch — with several files, the second
    // instance would reopen the first file's tabs and their unsaved edits.
    // Refuse before anything launches; chaining separate runs with one
    // --sandbox is still how to carry state on purpose.
    if a.sandbox.is_some() && scripts.len() > 1 {
        return Err(format!(
            "--sandbox names a single throwaway config root, and this run has {} script files — \
             a multi-file run starts one instance per file, each with its own sandbox. \
             Drop --sandbox, or run the files separately",
            scripts.len()
        ));
    }

    // The suite is only looked for when a script drives it: a run of
    // terminal scripts needs the terminal editors instead.
    let exe = if scripts.iter().any(|(_, _, s)| s.terminal.is_none()) {
        Some(uiharness::launch::find_suite(a.suite.as_deref())?)
    } else {
        None
    };
    for (_, _, s) in &scripts {
        if let Some(t) = &s.terminal {
            uiharness::term::find_editor(&t.app, a.term_bin.as_deref())?;
        }
    }
    // The format plugins a script's `plugin` lines name are built beside
    // this harness, like the terminal editors.
    let plugin_bin = if scripts.iter().any(|(_, _, s)| !s.plugins.is_empty()) {
        let dir = uiharness::launch::harness_dir()?;
        for name in scripts.iter().flat_map(|(_, _, s)| &s.plugins) {
            uiharness::launch::find_plugin(name, &dir)?;
        }
        Some(dir)
    } else {
        None
    };
    // The extension plugins a script's `ext-plugin` lines name are built
    // beside the suite (#2330).
    if let Some(exe) = &exe {
        for name in scripts.iter().flat_map(|(_, _, s)| &s.ext_plugins) {
            uiharness::launch::find_ext_plugin(name, exe)?;
        }
    }
    let run = Run::create(&a.run_dir).map_err(|e| format!("{}: {e}", a.run_dir.display()))?;
    // ⚠️ The default sandbox must be one no other run can name, because the app
    // persists into it: `quit` writes `session.json` plus a hot sidecar holding
    // each tab's live content, and the next launch restores those in preference
    // to the file on disk — a shared path would start run N+1 with run N's tabs
    // and their unsaved edits, exactly the "testing that instance's history"
    // the harness starts its own instance to avoid. Every file gets its own;
    // the per-file index keeps them apart inside one run.
    //
    // The process id is not enough on its own. `--keep` detaches the suite and
    // lets THIS process exit, which frees the id while that instance is still
    // up; a later run handed the same id would land on the same path. So the
    // name carries a timestamp too, and because no earlier run can have chosen
    // it, there is nothing here to clear. That matters more than the tidiness:
    // a recursive delete on a path someone else might hold is how a live
    // instance loses its discovery file and two runs end up driving one window.
    // A sandbox the caller named is theirs to manage (that is what `--sandbox`
    // is for: keeping one across runs — of one file).
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    // The suite starts on the named desktop (or the user's own, as today).
    // The `Desktop` outlives the run: its handle must stay open while this
    // thread is attached to it and every per-file instance is running on it.
    let desk = match &a.desktop {
        Some(name) => {
            let d = uiharness::desktop::Desktop::create(name)?;
            d.attach_current_thread()?;
            Some(d)
        }
        None => None,
    };

    // ⚠️ Which binary was driven, first line of every run. `find_suite` prefers
    // release over debug and does not compare dates, so a stale
    // `target/release/suite.exe` can quietly answer for the debug build someone
    // just made — a green run about code that was never built. Naming the file
    // is what makes that visible instead of mystifying.
    let mut out = match &exe {
        Some(exe) => format!("suite:    {}\n", exe.display()),
        None => String::new(),
    };
    out.push_str(&skipped);
    let mut all_passed = true;
    for (i, (path, base, script)) in scripts.iter().enumerate() {
        let sandbox = match &a.sandbox {
            Some(p) => p.clone(),
            None => run
                .dir()
                .join(format!("sandbox-{}-{stamp}-{i}", std::process::id())),
        };
        out.push_str(&format!("{}\n", path.display()));
        // A terminal script starts its editor at each `open`, in a
        // pseudo-terminal; there is no suite to launch or keep.
        if let Some(spec) = &script.terminal {
            let editor = match uiharness::term::find_editor(&spec.app, a.term_bin.as_deref()) {
                Ok(e) => e,
                Err(e) => {
                    all_passed = false;
                    out.push_str(&format!("  ERROR {e}\n"));
                    break;
                }
            };
            out.push_str(&format!("terminal: {}\n", editor.display()));
            let mut term = uiharness::term::Terminal::new(spec.clone(), editor, sandbox.clone());
            let outcome =
                uiharness::Runner::new(&mut term, &run, base, &sandbox).run_script(script);
            term.stop();
            all_passed &= outcome.passed();
            out.push_str(&outcome.report());
            out.push_str(&format!("sandbox:  {}\n", sandbox.display()));
            continue;
        }
        let Some(exe) = &exe else {
            unreachable!("the suite was found above for every suite script");
        };
        // The suite loads its format plugins once, at start, from the
        // sandbox: they go there before the launch.
        if let Some(dir) = &plugin_bin
            && let Err(e) = uiharness::launch::install_plugins(&sandbox, &script.plugins, dir)
        {
            all_passed = false;
            out.push_str(&format!("  ERROR {e}\n"));
            break;
        }
        // Its extension plugins too, into the folder the launch points it at.
        if let Err(e) = uiharness::launch::install_ext_plugins(&sandbox, &script.ext_plugins, exe) {
            all_passed = false;
            out.push_str(&format!("  ERROR {e}\n"));
            break;
        }
        // A harness instance reads its help manuals from the sandbox only.
        if let Err(e) = uiharness::launch::install_manuals(&sandbox, &script.manuals, base) {
            all_passed = false;
            out.push_str(&format!("  ERROR {e}\n"));
            break;
        }
        if script.start_screen
            && let Err(e) = uiharness::launch::request_start_screen(&sandbox)
        {
            all_passed = false;
            out.push_str(&format!("  ERROR {e}\n"));
            break;
        }
        if script.ext_fixture
            && let Err(e) =
                uiharness::launch::request_ext_fixture(&sandbox, script.ext_fixture_ribbon)
        {
            all_passed = false;
            out.push_str(&format!("  ERROR {e}\n"));
            break;
        }
        // A launch or connect failure stops the run rather than skipping to
        // the next file: the harness or the app is broken, not a case, and
        // the remaining files would hit the same wall. The error lands under
        // this file's path and the transcripts collected so far — the driven
        // binary, earlier files' reports — are still reported below.
        let (app, mut driver) =
            match launch_one(exe, &sandbox, desk.as_ref(), a.instance.as_deref()) {
                Ok(launched) => launched,
                Err(e) => {
                    all_passed = false;
                    let mut lines = e.lines();
                    if let Some(first) = lines.next() {
                        out.push_str(&format!("  ERROR {first}\n"));
                    }
                    for l in lines {
                        out.push_str(&format!("        {l}\n"));
                    }
                    break;
                }
            };
        let outcome = uiharness::Runner::new(&mut driver, &run, base, &sandbox).run_script(script);
        all_passed &= outcome.passed();
        out.push_str(&outcome.report());
        out.push_str(&format!("sandbox:  {}\n", sandbox.display()));

        // --keep leaves the LAST instance up for poking at; earlier files shut
        // down however their cases went, so a later file never sees them.
        if i + 1 == scripts.len() && a.keep {
            match &a.desktop {
                Some(name) => out.push_str(&format!(
                    "the instance is still running (pid {}) on desktop {name}; --keep was \
                     given — later shot/window/assert commands need --desktop {name}\n",
                    driver.pid()
                )),
                None => out.push_str(&format!(
                    "the instance is still running (pid {}); --keep was given\n",
                    driver.pid()
                )),
            }
            app.detach();
        } else {
            app.shutdown(Some(&driver));
        }
    }
    out.push_str(&format!("evidence: {}\n", run.dir().display()));

    if all_passed { Ok(out) } else { Err(out) }
}

/// Launch one per-file instance and verify that the instance answering is the
/// one this process started: the launch itself, the control connect (quoting
/// the exit reason when the app died first) and the pid match, as one
/// `Result` so a mid-run failure can be reported under its file's path
/// instead of discarding the transcripts collected so far.
fn launch_one(
    exe: &Path,
    sandbox: &Path,
    desk: Option<&uiharness::desktop::Desktop>,
    instance: Option<&str>,
) -> Result<(uiharness::launch::Launched, Driver), String> {
    let mut app = match desk {
        Some(d) => uiharness::launch::launch_on_desktop(exe, sandbox, d)?,
        None => uiharness::launch::launch(exe, sandbox)?,
    };
    let ctl = app.ctl_dir();

    let driver = match Driver::connect(&ctl, instance) {
        Ok(d) => d,
        // A refusal from the isolation gate exits before it ever publishes a
        // socket, so the connect timing out is the symptom and the exit is the
        // cause. Say both.
        Err(e) => {
            return Err(match app.exited() {
                Some(why) => format!("{e}\n{why}"),
                None => e,
            });
        }
    };

    // The instance that answered must be the one this process started. It is
    // the same check the unique sandbox makes unnecessary — and exactly
    // the reason to keep it: if the two ever disagree, a run would be driving
    // somebody else's window and reporting on it as if it were its own.
    if driver.pid() != app.pid() {
        let (found, ours) = (driver.pid(), app.pid());
        app.shutdown(None);
        return Err(format!(
            "the instance publishing itself in {} is pid {found}, but the one this run \
             started is pid {ours}; another harness instance is using this sandbox",
            ctl.display()
        ));
    }
    Ok((app, driver))
}

/// File a capture: `--out` if the caller named a file, otherwise under the
/// run's own directory in the folder named for the test that took it.
fn save(a: &Args, region: &str, img: &uiharness::Image) -> Result<PathBuf, String> {
    match &a.out {
        Some(p) => {
            uiharness::png::write(p, img).map_err(|e| format!("{}: {e}", p.display()))?;
            Ok(p.clone())
        }
        None => {
            let run =
                Run::create(&a.run_dir).map_err(|e| format!("{}: {e}", a.run_dir.display()))?;
            run.save(&a.test, region, img)
                .map_err(|e| format!("saving the capture: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The region names are listed in three places: the script parser's
    /// refusal, the `border` expectation's refusal and this usage text. A
    /// region added to one (as `gallery` was) must reach all three.
    #[test]
    fn every_region_list_names_the_same_regions() {
        assert_eq!(
            uiharness::script::REGION_WORDS,
            uiharness::expect::REGION_WORDS
        );
        let regions = USAGE.split("regions:").nth(1).unwrap();
        for word in uiharness::script::REGION_WORDS.split(", ") {
            assert!(
                regions.split_whitespace().any(|w| w == word),
                "usage lacks {word}"
            );
        }
    }

    fn parsed(words: &[&str]) -> Args {
        parse_from(words.iter().map(|word| (*word).to_string())).unwrap()
    }

    #[test]
    fn help_is_a_successful_parse_outcome() {
        let a = parsed(&["--help"]);
        assert!(a.help);
    }

    #[test]
    fn invalid_commands_and_arities_are_rejected_before_connecting() {
        assert!(
            command(&parsed(&["frobnicate"]))
                .unwrap_err()
                .contains("unknown command")
        );
        assert!(
            command(&parsed(&["rect"]))
                .unwrap_err()
                .contains("needs a region")
        );
        assert!(
            command(&parsed(&["ping", "extra"]))
                .unwrap_err()
                .contains("no arguments")
        );
        assert!(
            command(&parsed(&["call", "ping", "not-json"]))
                .unwrap_err()
                .contains("not JSON")
        );
    }

    /// `--desktop` is an option like the others: it may sit before the
    /// command and is lifted out of the words the command itself parses.
    #[test]
    fn desktop_is_parsed_as_an_option_anywhere_on_the_line() {
        let a = parsed(&["--desktop", "qa", "run", "x.uit"]);
        assert_eq!(a.desktop.as_deref(), Some("qa"));
        assert_eq!(a.rest, ["run", "x.uit"]);
    }

    #[test]
    fn desktop_without_a_value_is_a_parse_error() {
        let e = match parse_from(std::iter::once("--desktop".to_string())) {
            Ok(_) => panic!("a bare --desktop parsed"),
            Err(e) => e,
        };
        assert!(e.contains("--desktop needs a value"), "{e}");
    }
}
