use niri_ipc::socket::Socket;
use niri_ipc::{Action, Event, Request, Response, Workspace, WorkspaceReferenceArg};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;

type FocusCallback = Rc<dyn Fn(Option<u64>)>;

thread_local! {
    static FOCUS_LISTENERS: RefCell<Vec<FocusCallback>> = const { RefCell::new(Vec::new()) };
    static FOCUS_STARTED: RefCell<bool> = const { RefCell::new(false) };
}

pub fn subscribe_workspaces<F>(on_update: F)
where
    F: Fn(Vec<Workspace>) + 'static,
{
    let (tx, rx) = mpsc::channel::<Vec<Workspace>>();

    thread::spawn(move || {
        let Ok(mut socket) = Socket::connect() else {
            eprintln!("Failed to connect to $NIRI_SOCKET");
            return;
        };
        if !matches!(socket.send(Request::EventStream), Ok(Ok(Response::Handled))) {
            return;
        }

        let mut workspaces: Vec<Workspace> = Vec::new();
        let mut read_event = socket.read_events();

        while let Ok(event) = read_event() {
            match event {
                Event::WorkspacesChanged { workspaces: ws } => {
                    workspaces = ws;
                    let _ = tx.send(workspaces.clone());
                }
                Event::WorkspaceActivated { id, focused } => {
                    for w in &mut workspaces {
                        if w.id == id {
                            w.is_active = true;
                            w.is_focused = focused;
                        } else if focused {
                            w.is_focused = false;
                        }
                    }
                    let _ = tx.send(workspaces.clone());
                }
                _ => {}
            }
        }
    });

    gtk4::glib::timeout_add_local(std::time::Duration::from_millis(40), move || {
        while let Ok(ws) = rx.try_recv() {
            on_update(ws);
        }
        gtk4::glib::ControlFlow::Continue
    });
}

/// Watches niri's focused-window changes using a single shared event-stream
/// connection and timer across all shell modules.
pub fn subscribe_focus_changes<F>(on_change: F)
where
    F: Fn(Option<u64>) + 'static,
{
    FOCUS_LISTENERS.with(|l| l.borrow_mut().push(Rc::new(on_change)));

    let already_started = FOCUS_STARTED.with(|s| {
        let was = *s.borrow();
        *s.borrow_mut() = true;
        was
    });
    if already_started {
        return;
    }

    let (tx, rx) = mpsc::channel::<Option<u64>>();

    thread::spawn(move || {
        let Ok(mut socket) = Socket::connect() else {
            return;
        };
        if !matches!(socket.send(Request::EventStream), Ok(Ok(Response::Handled))) {
            return;
        }
        let mut read_event = socket.read_events();
        while let Ok(event) = read_event() {
            if let Event::WindowFocusChanged { id } = event {
                let _ = tx.send(id);
            }
        }
    });

    gtk4::glib::timeout_add_local(std::time::Duration::from_millis(40), move || {
        while let Ok(id) = rx.try_recv() {
            let listeners = FOCUS_LISTENERS.with(|l| l.borrow().clone());
            for cb in listeners {
                cb(id);
            }
        }
        gtk4::glib::ControlFlow::Continue
    });
}

pub fn focus_workspace(id: u64) {
    thread::spawn(move || {
        if let Ok(mut socket) = Socket::connect() {
            let _ = socket.send(Request::Action(Action::FocusWorkspace {
                reference: WorkspaceReferenceArg::Id(id),
            }));
        }
    });
}
