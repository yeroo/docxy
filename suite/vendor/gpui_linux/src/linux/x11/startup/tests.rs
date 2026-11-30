// Added for docxy (#2325): activation with a handed startup id, on a private Xvfb.

//! The startup id's time and `remove:` message, then the requests on the
//! wire. A "window manager" client on a private Xvfb (`super::super::xvfb`)
//! takes the root's redirect and property events, and the app's requests
//! are read back from it.

use super::*;
use crate::linux::x11::xvfb::Xvfb;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

#[test]
fn the_time_is_the_last_time_suffix_in_digits() {
    assert_eq!(startup_id_timestamp("foo_TIME12345"), Some(12345));
    assert_eq!(
        startup_id_timestamp("gnome-shell/docxy/1234-0-host_TIME98765"),
        Some(98765)
    );
    assert_eq!(
        startup_id_timestamp("a_TIME1_TIME2"),
        Some(2),
        "the last wins"
    );
    assert_eq!(startup_id_timestamp("_TIME0"), Some(0));
    assert_eq!(startup_id_timestamp("_TIME4294967295"), Some(u32::MAX));
}

#[test]
fn an_id_without_a_valid_time_has_none() {
    for id in [
        "",
        "no-time-here",
        "foo_TIME",
        "foo_TIME+5",
        "foo_TIME-5",
        "foo_TIME 5",
        "foo_TIME12x",
        "foo_TIME4294967296",
        "foo_TIME5_TIMEx",
        "foo_time5",
        "foo_TIME٣",
    ] {
        assert_eq!(startup_id_timestamp(id), None, "{id:?}");
    }
}

/// The text of `chunks`, up to the NUL that ends it.
fn text(chunks: &[[u8; 20]]) -> Vec<u8> {
    let bytes: Vec<u8> = chunks.concat();
    let end = bytes.iter().position(|&b| b == 0).expect("a NUL ends it");
    assert!(
        bytes[end..].iter().all(|&b| b == 0),
        "only zeros after the NUL"
    );
    assert!(
        bytes.len() - end <= 20,
        "the NUL is in the last chunk: {chunks:?}"
    );
    bytes[..end].to_vec()
}

#[test]
fn the_remove_message_quotes_and_escapes_the_id() {
    let chunks = startup_remove_chunks("a\"b\\c d_TIME1");
    assert_eq!(text(&chunks), br#"remove: ID="a\"b\\c d_TIME1""#);
    assert_eq!(chunks.len(), 2);
}

#[test]
fn a_short_remove_message_is_one_chunk() {
    let chunks = startup_remove_chunks("x");
    assert_eq!(chunks, vec![*b"remove: ID=\"x\"\0\0\0\0\0\0"]);
}

#[test]
fn a_message_a_whole_number_of_chunks_long_has_its_nul_in_a_chunk_of_its_own() {
    // `remove: ID=""` is 13 bytes; 7 more make 20, 27 more make 40.
    for (id, len) in [("1234567", 20), ("123456789012345678901234567", 40)] {
        let chunks = startup_remove_chunks(id);
        assert_eq!(chunks.len(), len / 20 + 1, "{id}");
        assert_eq!(chunks.last(), Some(&[0; 20]), "{id}");
        assert_eq!(text(&chunks).len(), len, "{id}");
    }
    // One short of a whole chunk: the NUL is the chunk's last byte.
    let chunks = startup_remove_chunks("123456");
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0][19], 0);
    assert_eq!(text(&chunks), b"remove: ID=\"123456\"");
}

#[test]
fn escaping_pushes_a_message_across_a_chunk() {
    // Six bytes fit one chunk with the NUL; the escape adds the seventh.
    assert_eq!(startup_remove_chunks("12345\"").len(), 2);
    assert_eq!(
        text(&startup_remove_chunks("12345\"")),
        b"remove: ID=\"12345\\\"\""
    );
    assert_eq!(startup_remove_chunks("12345a").len(), 1);
}

/// A private X server with a stand-in window manager and an app window.
struct Display {
    _xvfb: Xvfb,
    wm: RustConnection,
    app: RustConnection,
    atoms: XcbAtoms,
    root: xproto::Window,
    window: xproto::Window,
    done: xproto::Atom,
}

impl Display {
    fn start() -> Option<Display> {
        let xvfb = Xvfb::start()?;
        let (wm, screen) = RustConnection::connect(Some(&xvfb.display)).expect("wm connects");
        let root = wm.setup().roots[screen].root;
        wm.change_window_attributes(
            root,
            &xproto::ChangeWindowAttributesAux::new()
                .event_mask(EventMask::SUBSTRUCTURE_REDIRECT | EventMask::PROPERTY_CHANGE),
        )
        .expect("select")
        .check()
        .expect("the root's redirect is free on a bare Xvfb");

        let (app, _) = RustConnection::connect(Some(&xvfb.display)).expect("app connects");
        let atoms = XcbAtoms::new(&app).expect("intern").reply().expect("atoms");
        let done = app
            .intern_atom(false, b"DOCXY_TEST_DONE")
            .expect("intern")
            .reply()
            .expect("an atom")
            .atom;
        let window = app.generate_id().expect("an id");
        app.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &xproto::CreateWindowAux::new(),
        )
        .expect("create")
        .check()
        .expect("the window");
        Some(Display {
            _xvfb: xvfb,
            wm,
            app,
            atoms,
            root,
            window,
            done,
        })
    }

    /// The client messages the window manager got from the app, up to a
    /// marker the app sends after the requests under test.
    fn messages(&self) -> Vec<ClientMessageEvent> {
        let marker = ClientMessageEvent::new(32, self.window, self.done, [0u32; 5]);
        self.app
            .send_event(false, self.root, EventMask::PROPERTY_CHANGE, marker)
            .expect("marker");
        self.app.flush().expect("flush");
        let mut got = Vec::new();
        loop {
            match self.wm.wait_for_event().expect("an event") {
                Event::ClientMessage(m) if m.type_ == self.done => return got,
                Event::ClientMessage(m) => got.push(m),
                _ => {}
            }
        }
    }

    /// The `remove:` text that `messages` carry: a BEGIN, then INFOs only.
    fn remove_text(&self, messages: &[ClientMessageEvent]) -> String {
        let (first, rest) = messages.split_first().expect("a remove message");
        assert_eq!(first.type_, self.atoms._NET_STARTUP_INFO_BEGIN);
        let mut chunks = Vec::new();
        for m in messages {
            assert_eq!(m.format, 8);
            assert_eq!(m.window, self.window);
            chunks.push(m.data.as_data8());
        }
        for m in rest {
            assert_eq!(m.type_, self.atoms._NET_STARTUP_INFO);
        }
        String::from_utf8(text(&chunks)).expect("utf-8")
    }

    fn assert_active_window(&self, m: &ClientMessageEvent, time: u32) {
        assert_eq!(m.type_, self.atoms._NET_ACTIVE_WINDOW);
        assert_eq!(m.format, 32);
        assert_eq!(m.window, self.window);
        assert_eq!(m.data.as_data32(), [1, time, 0, 0, 0]);
    }
}

#[test]
fn activation_with_a_startup_id_is_at_its_time_then_removes_it() {
    let Some(x) = Display::start() else { return };
    let id = "gnome-shell/docxy/1234-0-host_TIME4242";
    send_activation(&x.app, x.root, x.window, &x.atoms, Some(id)).expect("sent");
    let got = x.messages();
    x.assert_active_window(&got[0], 4242);
    assert_eq!(x.remove_text(&got[1..]), format!("remove: ID=\"{id}\""));
}

#[test]
fn activation_without_a_token_is_gpuis_own_request() {
    let Some(x) = Display::start() else { return };
    send_activation(&x.app, x.root, x.window, &x.atoms, None).expect("sent");
    let got = x.messages();
    assert_eq!(got.len(), 1, "no remove message");
    x.assert_active_window(&got[0], x11rb::CURRENT_TIME);
}

#[test]
fn a_startup_id_without_a_time_activates_now_and_still_removes_it() {
    let Some(x) = Display::start() else { return };
    send_activation(&x.app, x.root, x.window, &x.atoms, Some("no-time")).expect("sent");
    let got = x.messages();
    x.assert_active_window(&got[0], x11rb::CURRENT_TIME);
    assert_eq!(x.remove_text(&got[1..]), "remove: ID=\"no-time\"");
}

#[test]
fn a_new_window_carries_the_startup_id_and_its_remove_waits_for_the_map() {
    let Some(x) = Display::start() else { return };
    let id = "kde;host;1234;5678;\"quoted\" \\ id_TIME99";
    set_startup_id(&x.app, x.window, &x.atoms, id).expect("sent");
    assert!(
        x.messages().is_empty(),
        "no remove: before the map, or the window manager finds no sequence for the id"
    );
    let property = x
        .app
        .get_property(
            false,
            x.window,
            x.atoms._NET_STARTUP_ID,
            x.atoms.UTF8_STRING,
            0,
            1024,
        )
        .expect("get")
        .reply()
        .expect("the property");
    assert_eq!(property.type_, x.atoms.UTF8_STRING);
    assert_eq!(property.format, 8);
    assert_eq!(property.value, id.as_bytes());

    // What `map_window` sends after the MapWindow.
    send_startup_remove(&x.app, x.root, x.window, &x.atoms, id).expect("sent");
    assert_eq!(
        x.remove_text(&x.messages()),
        r#"remove: ID="kde;host;1234;5678;\"quoted\" \\ id_TIME99""#
    );
}
