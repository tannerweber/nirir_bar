mod cli;

use async_channel::{Sender, bounded};
use clap::Parser;
use glib::clone;
use gtk::gdk::{
    self, ContentProvider, Display, DragAction, Monitor, prelude::*,
};
use gtk::{
    Align, Application, ApplicationWindow, Box, Button, CenterBox, CssProvider,
    DragSource, DropTarget, GestureClick, IconLookupFlags, IconTheme, Image,
    Label, Orientation, Popover, TextDirection, Widget, gio, glib, prelude::*,
};
use gtk4_layer_shell::{Edge, Layer, LayerShell};
use niri_ipc::{
    Action, Event, Request, Response, Window, Workspace, WorkspaceReferenceArg,
    socket::Socket,
};
use std::boxed;
use std::cell::RefCell;
use std::process::Command;

type Result<T> = std::result::Result<T, Error>;

const APP_ID: &str = "com.github.tannerweber.nirir_bar";
const TITLE: &str = "Nirir Bar";
const WORKSPACE_HEIGHT: i32 = 25;
const TEMP_WORK_NAME: &str = "NIRIR_TEMP_WORKSPACE";
const BAR_ITEM_SPACING: i32 = 5;

fn main() -> glib::ExitCode {
    let args = cli::Args::parse();
    let args_copy = args.clone();
    let app = Application::builder().application_id(APP_ID).build();
    app.connect_startup(move |_| {
        if let Err(err) = load_css(args_copy.clone()) {
            eprintln!("{err}");
            std::process::exit(1);
        }
    });
    app.connect_activate(move |app| {
        if let Err(err) = build_ui(app, args.clone()) {
            eprintln!("{err}");
            std::process::exit(1);
        }
    });
    app.run_with_args(&Vec::<String>::new())
}

#[derive(Debug, Clone, Default)]
struct AppState {
    niri: NiriState,
}

fn build_ui(app: &Application, args: cli::Args) -> Result<()> {
    let args = RefCell::new(args);
    let mut app_state = AppState::default();
    let display = Display::default().ok_or(Error::FailedToGetDisplay)?;
    let theme = IconTheme::for_display(&display);

    let (niri_sender, niri_receiver) = bounded::<Message>(1);
    gio::spawn_blocking(move || niri_event_sender(&niri_sender));

    // Store references to widgets
    let monitors: Vec<Monitor> = get_monitors(&display)?;
    let mut app_windows: Vec<ApplicationWindow> = Vec::new();
    let mut workspaces_lists: Vec<Box> = Vec::new();

    // Create an ApplicationWindow for each monitor
    for m in monitors {
        let window_content = CenterBox::builder()
            .orientation(Orientation::Vertical)
            .css_classes(["main-window"])
            .build();
        let section_center = Box::builder()
            .css_classes(["section"])
            .orientation(Orientation::Vertical)
            .spacing(BAR_ITEM_SPACING)
            .build();
        let list = Box::builder()
            .css_classes(["workspace-list"])
            .orientation(Orientation::Vertical)
            .build();
        let app_launcher_button = make_app_launcher_button(
            args.borrow().app_launcher_command.as_deref(),
        );

        section_center.append(&list);

        if let Some(b) = app_launcher_button {
            section_center.append(&b);
        }

        window_content.set_center_widget(Some(&section_center));

        let app_window = ApplicationWindow::new(app);
        app_window.init_layer_shell();
        app_window.set_layer(Layer::Top);
        app_window.auto_exclusive_zone_enable();
        app_window.set_monitor(Some(&m));
        app_window.set_anchor(Edge::Left, true);
        app_window.set_default_size(0, m.geometry().height());
        app_window.set_margin_bottom(args.borrow().margin_vertical);
        app_window.set_title(Some(TITLE));
        app_window.set_child(Some(&window_content));
        app_window.set_focusable(true);

        app_windows.push(app_window);
        workspaces_lists.push(list);
    }

    // Execute niri messages thread
    glib::spawn_future_local(clone!(
        #[strong]
        workspaces_lists,
        #[strong]
        args,
        async move {
            let result: Result<()> = async {
                let mut popovers: Vec<Popover> = Vec::new();
                while let Ok(msg) = niri_receiver.recv().await {
                    if args.borrow().verbose {
                        eprintln!("MESSAGE RECEIVED: {msg:?}");
                    }

                    // Update app_state
                    match msg {
                        Message::Event(event) => {
                            app_state.niri.apply_event(event)?;
                        }
                        Message::NiriState(niri_state) => {
                            app_state.niri = niri_state;
                        }
                    }

                    unparent_popovers(&popovers);
                    clear_workspaces_list(&workspaces_lists);

                    // Create a home button for each list
                    for list in &workspaces_lists {
                        if !args.borrow().no_home_button {
                            let output = get_output(list)?;
                            let active = app_state
                                .niri
                                .is_last_workspace_active(&output)?;
                            let home_button = make_home_button(active);
                            let last_workspace_id = app_state
                                .niri
                                .get_last_workspace_id(&output)?;
                            home_button.connect_clicked(move |_| {
                                #[allow(clippy::unwrap_used)]
                                let _ = focus_workspace(last_workspace_id);
                            });
                            let wrapper = Box::builder()
                                .css_classes(["wrapper"])
                                .halign(Align::Center)
                                .build();
                            wrapper.append(&home_button);
                            list.append(&wrapper);
                        }
                    }

                    // Create all widgets for the workspaces list
                    for workspace in &app_state.niri.workspaces {
                        let workspace_id = workspace.id;
                        let workspace_idx = workspace.idx;
                        let workspace_is_active = workspace.is_active;
                        let workspace_output = workspace
                            .output
                            .as_ref()
                            .ok_or(Error::WorkspaceHasNoOutput)?;
                        let workspace_box = make_workspace_content_box(
                            workspace_is_active,
                            workspace_id,
                        );

                        // Make the widget for the windows on this workspace
                        for window in &app_state.niri.windows {
                            if let Some(ws_id) = window.workspace_id
                                && ws_id == workspace_id
                            {
                                let app_icon_button = make_app_icon_button(
                                    workspace,
                                    window,
                                    &theme,
                                    &mut popovers,
                                );
                                workspace_box.append(&app_icon_button);
                            }
                        }

                        // Append the workspace row to the correct list
                        for list in &workspaces_lists {
                            let list_widget_output = get_output(list)?;
                            let ws_output = workspace
                                .output
                                .as_ref()
                                .ok_or(Error::WorkspaceHasNoOutput)?;

                            // Check if the workspace is on this output
                            if *ws_output == list_widget_output {
                                let middle_row = make_middle_row_content_box(
                                    args.borrow().workspace_gap,
                                    workspace_idx,
                                    workspace_output,
                                );
                                list.append(&middle_row);
                                list.append(&workspace_box);
                            }
                        }
                    }
                }
                Ok(())
            }
            .await;
            if let Err(err) = result {
                eprintln!("Niri event thread received an error: {err}");
            }
        }
    ));

    for w in &app_windows {
        w.present();
    }

    Ok(())
}

#[derive(Debug, Clone, Default)]
struct NiriState {
    workspaces: Vec<Workspace>,
    windows: Vec<Window>,
}

impl NiriState {
    #[allow(clippy::too_many_lines)]
    fn apply_event(&mut self, event: Event) -> Result<()> {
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

    fn is_last_workspace_active(&self, output: &str) -> Result<bool> {
        let id = self.get_last_workspace_id(output)?;
        for w in &self.workspaces {
            if w.id == id {
                return Ok(w.is_active);
            }
        }
        Ok(false)
    }

    fn get_last_workspace_id(&self, output: &str) -> Result<u64> {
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

fn niri_event_sender(sender: &Sender<Message>) -> Result<()> {
    let mut niri_state = NiriState::default();
    let mut niri_socket = Socket::connect()?;
    let reply = niri_socket
        .send(Request::Workspaces)
        .map_err(|_| Error::NiriCommunication)?
        .map_err(Error::Niri)?;

    if let Response::Workspaces(workspaces) = reply {
        niri_state.workspaces = workspaces;
    }

    let reply = niri_socket
        .send(Request::Windows)
        .map_err(|_| Error::NiriCommunication)?
        .map_err(Error::Niri)?;

    if let Response::Windows(windows) = reply {
        niri_state.windows = windows;
    }

    sender
        .send_blocking(Message::NiriState(niri_state))
        .map_err(|err| Error::AsyncChannelSend(boxed::Box::new(err)))?;

    let reply = niri_socket
        .send(Request::EventStream)
        .map_err(|_| Error::NiriCommunication)?;
    match reply {
        Ok(Response::Handled) => {
            let mut read_event = niri_socket.read_events();
            while let Ok(event) = read_event() {
                sender.send_blocking(Message::Event(event)).map_err(|err| {
                    Error::AsyncChannelSend(boxed::Box::new(err))
                })?;
            }
            Ok(())
        }
        Ok(_) => Err(Error::NiriCommunication),
        Err(err) => Err(Error::Niri(err)),
    }
}

fn make_tooltip(
    workspace_idx: u8,
    workspace_name: Option<&str>,
    app_id: &str,
    app_title: Option<&str>,
) -> String {
    format!(
        "{} : {}\n{}\n{}",
        workspace_idx,
        workspace_name.unwrap_or(""),
        app_id,
        app_title.unwrap_or("")
    )
}

fn clear_workspaces_list(lists: &[Box]) {
    for list in lists {
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
    }
}

fn unparent_popovers(popovers: &[Popover]) {
    for p in popovers {
        p.unparent();
    }
}

fn make_workspace_content_box(active: bool, workspace_id: u64) -> Box {
    let css_class = if active {
        "workspace-row-active"
    } else {
        "workspace-row-inactive"
    };
    let content_box = Box::builder()
        .orientation(Orientation::Vertical)
        .spacing(0)
        .css_classes([css_class])
        .height_request(WORKSPACE_HEIGHT)
        .build();
    let gesture = GestureClick::new();
    gesture.connect_released(clone!(move |_, _, _, _| {
        let _ = focus_workspace(workspace_id);
    }));
    content_box.add_controller(gesture);
    let row_drop_target = DropTarget::new(u64::static_type(), DragAction::MOVE);
    row_drop_target.connect_drop(move |_, value, _, _| {
        value.get::<u64>().is_ok_and(|wid| {
            let _ = move_window_to_workspace(wid, workspace_id);
            true
        })
    });
    row_drop_target.connect_enter(
        #[allow(clippy::unwrap_used)]
        move |dt, _, _| {
            let the_box: Box = dt.widget().unwrap().downcast().unwrap();
            the_box.set_css_classes(&["workspace-row-drop-hover"]);
            DragAction::NONE
        },
    );
    row_drop_target.connect_leave(
        #[allow(clippy::unwrap_used)]
        move |dt| {
            let the_box: Box = dt.widget().unwrap().downcast().unwrap();
            the_box.set_css_classes(&[css_class]);
        },
    );
    content_box.add_controller(row_drop_target);
    content_box
}

fn make_middle_row_content_box(height: i32, idx: u8, output: &str) -> Box {
    let output = output.to_string();
    let middle_row = Box::builder()
        .spacing(0)
        .css_classes(["middle-row"])
        .height_request(height)
        .build();
    let middle_row_drop_target =
        DropTarget::new(u64::static_type(), DragAction::MOVE);
    middle_row_drop_target.connect_drop(clone!(
        #[strong]
        output,
        move |_, value, _, _| {
            value.get::<u64>().is_ok_and(|wid| {
                let _ = move_window_between_workspaces(wid, idx, &output);
                true
            })
        },
    ));
    middle_row_drop_target.connect_enter(
        #[allow(clippy::unwrap_used)]
        move |dt, _, _| {
            let the_box: Box = dt.widget().unwrap().downcast().unwrap();
            the_box.set_css_classes(&["middle-row-drop-hover"]);
            DragAction::NONE
        },
    );
    middle_row_drop_target.connect_leave(
        #[allow(clippy::unwrap_used)]
        move |dt| {
            let the_box: Box = dt.widget().unwrap().downcast().unwrap();
            the_box.set_css_classes(&["middle-row"]);
        },
    );

    middle_row.add_controller(middle_row_drop_target);
    middle_row
}

fn make_app_icon_button(
    workspace: &Workspace,
    window: &Window,
    theme: &IconTheme,
    popovers: &mut Vec<Popover>,
) -> Button {
    let workspace_id = workspace.id;
    let window_id = window.id;
    let tooltip = make_tooltip(
        workspace.idx,
        workspace.name.as_deref(),
        window.app_id.as_deref().unwrap_or(""),
        window.title.as_deref(),
    );
    let css_class = if window.is_focused {
        "app-button-focused"
    } else {
        "app-button-unfocused"
    };
    let button = Button::builder()
        .css_classes([css_class])
        .child(
            &Image::builder()
                .icon_name(window.app_id.as_deref().unwrap_or(""))
                .icon_size(gtk::IconSize::Large)
                .tooltip_text(tooltip)
                .build(),
        )
        .build();

    button.connect_clicked(clone!(
        #[strong]
        window_id,
        move |_| {
            let _ = focus_window(window_id);
        }
    ));

    // Drag app icons
    let drag_source = DragSource::builder()
        .actions(DragAction::MOVE)
        .button(0)
        .content(&ContentProvider::for_value(&window_id.to_value()))
        .build();
    drag_source.set_icon(
        Some(&theme.lookup_icon(
            window.app_id.as_deref().unwrap_or(""),
            &[],
            32,
            32,
            TextDirection::None,
            IconLookupFlags::empty(),
        )),
        0,
        0,
    );
    button.add_controller(drag_source);

    // Move app icons to a new workspace
    let drop_target = DropTarget::new(u64::static_type(), DragAction::MOVE);
    drop_target.connect_drop(move |_, value, _, _| {
        value.get::<u64>().is_ok_and(|wid| {
            let _ = move_window_to_workspace(wid, workspace_id);
            true
        })
    });
    button.add_controller(drop_target);

    // Quit button popover
    if let Some(window_procid) = window.pid {
        let quit_button = make_quit_button();
        quit_button.connect_clicked(clone!(
            #[strong]
            window_procid,
            move |_| {
                #[allow(clippy::unwrap_used)]
                sigterm(window_procid).unwrap();
            }
        ));
        let popover = Popover::builder()
            .css_classes(["app-popover-menu"])
            .has_arrow(false)
            .child(&quit_button)
            .build();
        popover.set_parent(&button);
        popovers.push(popover.clone());
        let popover_gesture = GestureClick::new();
        popover_gesture.set_button(gdk::BUTTON_SECONDARY);
        popover_gesture.connect_released(clone!(move |_, _, _, _| {
            popover.popup();
        }));

        button.add_controller(popover_gesture);
    }

    button
}

fn make_quit_button() -> Button {
    let label = Label::new(Some("Quit"));
    let wrapper = Box::builder().build();
    wrapper.append(&label);
    Button::builder()
        .css_classes(["quit-button"])
        .child(&wrapper)
        .build()
}

fn make_app_launcher_button(command: Option<&str>) -> Option<Box> {
    command.map_or_else(
        || None,
        |c| {
            let c = c.to_string();
            let add_button_wrapper = Box::builder()
                .css_classes(["wrapper"])
                .halign(Align::Center)
                .build();
            let add_button = Button::builder()
                .css_classes(["app-launcher-button"])
                .child(
                    &Image::builder()
                        .icon_name("feather-plus-symbolic")
                        .css_classes(["app-launcher-icon"])
                        .icon_size(gtk::IconSize::Large)
                        .tooltip_text("Launch App")
                        .build(),
                )
                .build();
            add_button_wrapper.append(&add_button);

            add_button.connect_clicked(move |_| {
                spawn_app_launcher(&c);
            });
            Some(add_button_wrapper)
        },
    )
}

fn make_home_button(focused: bool) -> Button {
    let css_class = if focused {
        "home-button-focused"
    } else {
        "home-button-unfocused"
    };
    Button::builder()
        .css_classes([css_class])
        .child(
            &Image::builder()
                .icon_name("go-home-symbolic")
                .css_classes(["home-button-icon"])
                .icon_size(gtk::IconSize::Large)
                .tooltip_text("Go Home")
                .build(),
        )
        .build()
}

fn move_window_to_workspace(window_id: u64, workspace_id: u64) -> Result<()> {
    Socket::connect()?
        .send(Request::Action(Action::MoveWindowToWorkspace {
            window_id: Some(window_id),
            reference: WorkspaceReferenceArg::Id(workspace_id),
            focus: false,
        }))
        .map_err(|_| Error::NiriCommunication)?
        .map_err(Error::Niri)?;

    Ok(())
}

fn move_window_to_workspace_name(
    socket: &mut Socket,
    window_id: u64,
    workspace_name: &str,
) -> Result<()> {
    socket
        .send(Request::Action(Action::MoveWindowToWorkspace {
            window_id: Some(window_id),
            reference: WorkspaceReferenceArg::Name(workspace_name.to_string()),
            focus: false,
        }))
        .map_err(|_| Error::NiriCommunication)?
        .map_err(Error::Niri)?;

    Ok(())
}

fn name_last_workspace(socket: &mut Socket, output: &str) -> Result<()> {
    match socket
        .send(Request::Workspaces)
        .map_err(|_| Error::NiriCommunication)?
        .map_err(Error::Niri)?
    {
        Response::Workspaces(workspaces) => {
            let id = NiriState {
                workspaces,
                windows: vec![],
            }
            .get_last_workspace_id(output)?;
            socket
                .send(Request::Action(Action::SetWorkspaceName {
                    name: TEMP_WORK_NAME.to_string(),
                    workspace: Some(WorkspaceReferenceArg::Id(id)),
                }))
                .map_err(|_| Error::NiriCommunication)?
                .map_err(Error::Niri)?;
            Ok(())
        }
        _ => Err(Error::NiriCommunication),
    }
}

/// Moves the window to a new workspace above the one specified.
fn move_window_between_workspaces(
    window_id: u64,
    desination_index: u8,
    workspace_output: &str,
) -> Result<()> {
    let desination_idx = desination_index.into();
    let mut socket = Socket::connect()?;
    name_last_workspace(&mut socket, workspace_output)?;

    socket
        .send(Request::Action(Action::MoveWorkspaceToIndex {
            index: desination_idx,
            reference: Some(WorkspaceReferenceArg::Name(
                TEMP_WORK_NAME.to_string(),
            )),
        }))
        .map_err(|_| Error::NiriCommunication)?
        .map_err(Error::Niri)?;

    move_window_to_workspace_name(&mut socket, window_id, TEMP_WORK_NAME)?;
    unset_temp_workspace_name(&mut socket)?;

    Ok(())
}

fn unset_temp_workspace_name(socket: &mut Socket) -> Result<()> {
    socket
        .send(Request::Action(Action::UnsetWorkspaceName {
            reference: Some(WorkspaceReferenceArg::Name(
                TEMP_WORK_NAME.to_string(),
            )),
        }))
        .map_err(|_| Error::NiriCommunication)?
        .map_err(Error::Niri)?;

    Ok(())
}

fn focus_window(window_id: u64) -> Result<()> {
    Socket::connect()?
        .send(Request::Action(Action::FocusWindow { id: window_id }))
        .map_err(|_| Error::NiriCommunication)?
        .map_err(Error::Niri)?;

    Ok(())
}

fn focus_workspace(workspace_id: u64) -> Result<()> {
    Socket::connect()?
        .send(Request::Action(Action::FocusWorkspace {
            reference: WorkspaceReferenceArg::Id(workspace_id),
        }))
        .map_err(|_| Error::NiriCommunication)?
        .map_err(Error::Niri)?;

    Ok(())
}

fn sigterm(pid: i32) -> std::io::Result<()> {
    let status = Command::new("kill")
        .arg("-TERM")
        .arg(pid.to_string())
        .status()?;

    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("kill exited with {status}")))
    }
}

fn get_output(w: &impl IsA<Widget>) -> Result<String> {
    Ok(w.display()
        .monitor_at_surface(
            &w.native()
                .ok_or(Error::FailedToGetWidgetOutput)?
                .surface()
                .ok_or(Error::FailedToGetWidgetOutput)?,
        )
        .ok_or(Error::FailedToGetWidgetOutput)?
        .connector()
        .ok_or(Error::FailedToGetWidgetOutput)?
        .to_string())
}

fn spawn_app_launcher(command: &str) {
    let _ = Command::new("sh").args(["-c", command]).spawn();
}

fn load_css(args: cli::Args) -> Result<()> {
    let app_launcher_button_color = args.app_launcher_button_color;
    let primary_bg_color = args.primary_bg_color;
    let home_button_color = args.home_button_color;

    let provider = CssProvider::new();
    provider.load_from_string(&format!(
        ":root {{
           --primary-bg-color: #{primary_bg_color};
           --dark-bg-color: #11111b;

           --app-bg-color-focused: #555577;
           --app-bg-color-hover: #666688;

           --drop-hover-color: #222244;
           --drop-hover-middle-color: #444466;

           --focused-workspace-border-color: #aaaacc;

           --menu-item-color: #303040;
           --menu-item-color-hover: #404050;
           --menu-item-color-active: #505060;

           --app-launcher-button-color: #{app_launcher_button_color};
           --home-button-color: #{home_button_color};

           --border-radius: 6px;
        }}\n{}",
        include_str!("style.css")
    ));

    // Add the provider to the default screen
    gtk::style_context_add_provider_for_display(
        &Display::default().ok_or(Error::FailedToGetDisplay)?,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    Ok(())
}

fn get_monitors(display: &Display) -> Result<Vec<Monitor>> {
    let mut monitors: Vec<Monitor> = Vec::new();
    let display_monitors = display.monitors();

    for result in &display_monitors {
        let monitor: Monitor = result
            .map_err(|_| Error::DowncastLogic)?
            .downcast()
            .map_err(|_| Error::DowncastLogic)?;
        monitors.push(monitor);
    }

    Ok(monitors)
}

#[derive(Debug, Clone)]
enum Message {
    Event(Event),
    NiriState(NiriState),
}

#[derive(Debug)]
pub enum Error {
    AsyncChannelSend(boxed::Box<dyn std::error::Error + Send>),
    DowncastLogic,
    FailedToGetDisplay,
    FailedToGetWidgetOutput,
    Io(std::io::Error),
    Niri(String),
    NiriCommunication,
    WorkspaceHasNoOutput,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::AsyncChannelSend(ref err) => {
                write!(f, "async_channel send error: {err}")
            }
            Self::DowncastLogic => {
                write!(f, "glib downcast logic error")
            }
            Self::FailedToGetDisplay => {
                write!(f, "Failed to get gdk display error")
            }
            Self::FailedToGetWidgetOutput => {
                write!(f, "Failed to get the output of a widget error")
            }
            Self::Io(ref err) => {
                write!(f, "STD IO error: {err}")
            }
            Self::Niri(ref err) => {
                write!(f, "Niri error: {err}")
            }
            Self::NiriCommunication => {
                write!(f, "Communiation with niri error")
            }
            Self::WorkspaceHasNoOutput => {
                write!(f, "A niri workspace has no output error")
            }
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}
