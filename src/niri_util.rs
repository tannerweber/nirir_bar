use crate::error::{Error, Result};
use async_channel::Sender;
use niri_ipc::{
    Action, Event, Request, Response, Window, Workspace, WorkspaceReferenceArg,
    socket::Socket,
};
use std::boxed;

const TEMP_WORK_NAME: &str = "NIRIR_TEMP_WORKSPACE";

#[derive(Debug, Clone)]
pub enum Message {
    Event(Event),
    NiriState(NiriState),
}

#[derive(Debug, Clone, Default)]
pub struct NiriState {
    pub workspaces: Vec<Workspace>,
    pub windows: Vec<Window>,
}

impl NiriState {
    #[allow(clippy::too_many_lines)]
    pub fn apply_event(&mut self, event: Event) -> Result<()> {
        use Event as E;
        match event {
            E::WorkspacesChanged { workspaces } => {
                self.workspaces = workspaces;
            }
            E::WorkspaceActivated { id, focused } => {
                let mut newly_activated_output = None;
                for w in &mut self.workspaces {
                    w.is_focused = !focused;
                    if w.id == id {
                        newly_activated_output.clone_from(&w.output);
                        w.is_active = true;
                        w.is_focused = focused;
                    }
                }
                if let Some(output) = newly_activated_output {
                    for w in &mut self.workspaces {
                        if *w
                            .output
                            .as_ref()
                            .ok_or(Error::WorkspaceHasNoOutput)?
                            == output
                            && w.id != id
                        {
                            w.is_active = false;
                        }
                    }
                }
            }
            E::WorkspaceActiveWindowChanged {
                workspace_id,
                active_window_id,
            } => {
                for w in &mut self.workspaces {
                    if w.id == workspace_id {
                        w.active_window_id = active_window_id;
                        break;
                    }
                }
            }
            E::WindowsChanged { windows } => {
                self.windows = windows;
            }
            E::WindowOpenedOrChanged { window } => {
                let mut opened = true;
                for w in &mut self.windows {
                    if w.id == window.id {
                        *w = window.clone();
                        opened = false;
                        break;
                    }
                }
                if opened {
                    for w in &mut self.windows {
                        w.is_focused = false;
                    }
                }
                if opened {
                    self.windows.push(window);
                }
            }
            E::WindowClosed { id } => {
                let mut index = 0;
                for (i, w) in self.windows.iter().enumerate() {
                    if w.id == id {
                        index = i;
                    }
                }
                self.windows.swap_remove(index);
            }
            E::WindowFocusChanged { id: window_id } => {
                for w in &mut self.windows {
                    w.is_focused = false;
                }
                if let Some(window_id) = window_id {
                    for w in &mut self.windows {
                        if w.id == window_id {
                            w.is_focused = true;
                            break;
                        }
                    }
                }
            }
            E::WindowLayoutsChanged { changes: _ } => {}
            _ => (),
        }

        self.workspaces.sort_by_key(|w| w.idx);
        self.windows.sort_by_key(|w| {
            w.layout.pos_in_scrolling_layout.unwrap_or((1, 1)).0
        });

        #[cfg(debug_assertions)]
        {
            let mut count: u64 = 0;
            for w in &self.windows {
                if w.is_focused {
                    count = count.saturating_add(1);
                }
            }
            debug_assert!(count <= 1, "Niri event handling logic is incorrect");
        }

        Ok(())
    }

    pub fn is_last_workspace_active(&self, output: &str) -> Result<bool> {
        let id = self.get_last_workspace_id(output)?;
        for w in &self.workspaces {
            if w.id == id {
                return Ok(w.is_active);
            }
        }
        Ok(false)
    }

    pub fn get_last_workspace_id(&self, output: &str) -> Result<u64> {
        let mut last_workspace_id: u64 = 0;
        let mut last_workspace_index: u8 = 0;
        for workspace in &self.workspaces {
            if workspace
                .output
                .as_deref()
                .ok_or(Error::WorkspaceHasNoOutput)?
                == output
                && workspace.idx >= last_workspace_index
            {
                last_workspace_index = workspace.idx;
                last_workspace_id = workspace.id;
            }
        }

        Ok(last_workspace_id)
    }
}

pub fn niri_event_sender(sender: &Sender<Message>) -> Result<()> {
    let mut niri_state = NiriState::default();
    let mut niri_socket = Socket::connect()?;

    let response = send(&mut niri_socket, Request::Workspaces)?;
    if let Response::Workspaces(workspaces) = response {
        niri_state.workspaces = workspaces;
    }

    let response = send(&mut niri_socket, Request::Windows)?;
    if let Response::Windows(windows) = response {
        niri_state.windows = windows;
    }

    sender
        .send_blocking(Message::NiriState(niri_state))
        .map_err(|err| Error::AsyncChannelSend(boxed::Box::new(err)))?;

    let response = send(&mut niri_socket, Request::EventStream)?;
    match response {
        Response::Handled => {
            let mut read_event = niri_socket.read_events();
            while let Ok(event) = read_event() {
                sender.send_blocking(Message::Event(event)).map_err(|err| {
                    Error::AsyncChannelSend(boxed::Box::new(err))
                })?;
            }
            Ok(())
        }
        _ => Err(Error::NiriIpcUnexpectedResponse),
    }
}

pub fn send(socket: &mut Socket, request: Request) -> Result<Response> {
    socket
        .send(request)
        .map_err(|_| Error::NiriCommunication)?
        .map_err(Error::Niri)
}

pub fn focus_window(window_id: u64) -> Result<()> {
    send(
        &mut Socket::connect()?,
        Request::Action(Action::FocusWindow { id: window_id }),
    )
    .map(drop)
}

pub fn focus_workspace(workspace_id: u64) -> Result<()> {
    send(
        &mut Socket::connect()?,
        Request::Action(Action::FocusWorkspace {
            reference: WorkspaceReferenceArg::Id(workspace_id),
        }),
    )
    .map(drop)
}

pub fn move_window_to_workspace(
    window_id: u64,
    workspace_id: u64,
) -> Result<()> {
    send(
        &mut Socket::connect()?,
        Request::Action(Action::MoveWindowToWorkspace {
            window_id: Some(window_id),
            reference: WorkspaceReferenceArg::Id(workspace_id),
            focus: false,
        }),
    )
    .map(drop)
}

/// Moves the window to a new workspace above the one specified.
pub fn move_window_between_workspaces(
    window_id: u64,
    desination_index: u8,
    workspace_output: &str,
) -> Result<()> {
    let desination_idx = desination_index.into();
    let mut socket = Socket::connect()?;
    name_last_workspace(&mut socket, workspace_output)?;

    send(
        &mut socket,
        Request::Action(Action::MoveWorkspaceToIndex {
            index: desination_idx,
            reference: Some(WorkspaceReferenceArg::Name(
                TEMP_WORK_NAME.to_string(),
            )),
        }),
    )?;

    move_window_to_workspace_name(&mut socket, window_id, TEMP_WORK_NAME)?;
    unset_temp_workspace_name(&mut socket)?;

    Ok(())
}

pub fn move_window_to_workspace_name(
    socket: &mut Socket,
    window_id: u64,
    workspace_name: &str,
) -> Result<()> {
    send(
        socket,
        Request::Action(Action::MoveWindowToWorkspace {
            window_id: Some(window_id),
            reference: WorkspaceReferenceArg::Name(workspace_name.to_string()),
            focus: false,
        }),
    )
    .map(drop)
}

pub fn unset_temp_workspace_name(socket: &mut Socket) -> Result<()> {
    send(
        socket,
        Request::Action(Action::UnsetWorkspaceName {
            reference: Some(WorkspaceReferenceArg::Name(
                TEMP_WORK_NAME.to_string(),
            )),
        }),
    )
    .map(drop)
}

pub fn name_last_workspace(socket: &mut Socket, output: &str) -> Result<()> {
    match send(socket, Request::Workspaces)? {
        Response::Workspaces(workspaces) => {
            let id = NiriState {
                workspaces,
                windows: vec![],
            }
            .get_last_workspace_id(output)?;

            send(
                socket,
                Request::Action(Action::SetWorkspaceName {
                    name: TEMP_WORK_NAME.to_string(),
                    workspace: Some(WorkspaceReferenceArg::Id(id)),
                }),
            )
            .map(drop)
        }
        _ => Err(Error::NiriCommunication),
    }
}

pub fn close_window(window_id: u64) -> Result<()> {
    send(
        &mut Socket::connect()?,
        Request::Action(Action::CloseWindow {
            id: Some(window_id),
        }),
    )
    .map(drop)
}

pub fn spawn_app_launcher(command: &str) -> Result<()> {
    send(
        &mut Socket::connect()?,
        Request::Action(Action::SpawnSh {
            command: command.to_string(),
        }),
    )
    .map(drop)
}
