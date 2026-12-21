use async_channel::bounded;
use clap::Parser;
use glib::{DateTime, clone};
use gtk::gdk::{ContentProvider, Display, DragAction, Monitor, prelude::*};
use gtk::{
    Application, ApplicationWindow, Box, Button, CenterBox, CssProvider,
    DragSource, DropTarget, GestureClick, IconLookupFlags, IconTheme, Image,
    Label, Orientation, TextDirection, gio, glib, prelude::*,
};
use gtk4_layer_shell::{Edge, Layer, LayerShell};
use niri_ipc::{
    Action, Event, Request, Response, Window, Workspace, WorkspaceReferenceArg,
    socket,
};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const APP_ID: &str = "com.github.tannerweber.nirir_bar";
const TITLE: &str = "Nirir Bar";
const WORKSPACE_WIDTH: i32 = 25;
const MIDDLE_WORKSPACE_WIDTH: i32 = 25;
const TEMP_WORK_NAME: &str = "NIRIR_TEMP_WORKSPACE";
const TIME_FORMAT: &str = "%l:%M %p - %A %b %d";
const BAR_ITEM_SPACING: i32 = 5;

static VERBOSE: AtomicBool = AtomicBool::new(false);

fn main() -> glib::ExitCode {
    let args = Args::parse();
    VERBOSE.store(args.verbose, Ordering::Relaxed);

    let app = Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| load_css());
    app.connect_activate(build_ui_wrapper);
    app.run_with_args(&Vec::<String>::new())
}

#[derive(Debug, Clone, Default)]
struct AppState {
    niri_state: NiriState,
}

fn build_ui_wrapper(app: &Application) {
    if let Err(err) = build_ui(app) {
        eprintln!("{err}");
    }
}

fn build_ui(app: &Application) -> Result<(), std::io::Error> {
    let mut app_state = AppState::default();
    let mut niri_socket = socket::Socket::connect()?;
    let theme = IconTheme::for_display(&Display::default().unwrap());

    // Channel for communicating with niri receiver thread
    let (sender, receiver) = bounded::<Message>(1);

    // Thread for receiving events from niri
    gio::spawn_blocking(move || {
        let mut niri_state = NiriState::default();
        let reply = niri_socket.send(Request::Workspaces).unwrap().unwrap();

        if let Response::Workspaces(workspaces) = reply {
            niri_state.workspaces = workspaces;
        }

        let reply = niri_socket.send(Request::Windows).unwrap().unwrap();

        if let Response::Windows(windows) = reply {
            niri_state.windows = windows;
        }

        sender
            .send_blocking(Message::NiriState(niri_state))
            .unwrap();

        let reply = niri_socket.send(Request::EventStream).unwrap();
        if matches!(reply, Ok(Response::Handled)) {
            let mut read_event = niri_socket.read_events();
            while let Ok(event) = read_event() {
                sender.send_blocking(Message::Event(event)).unwrap();
            }
        }
    });

    // Channel for communicating with datetime
    let (time_sender, time_receiver) = bounded::<DateTime>(1);

    // Thread for date and time
    gio::spawn_blocking(move || {
        loop {
            let datetime = DateTime::now_local().unwrap();
            time_sender.send_blocking(datetime).unwrap();
            std::thread::sleep(Duration::from_millis(500));
        }
    });

    // Channel for communicating with wpctl
    let (volume_sender, volume_receiver) = bounded::<f64>(1);

    // Thread for wpctl
    gio::spawn_blocking(move || {
        loop {
            let child = Command::new("wpctl")
                .args(["get-volume", "@DEFAULT_AUDIO_SINK@"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let stdout =
                String::from_utf8(child.wait_with_output().unwrap().stdout)
                    .unwrap()
                    .trim()
                    .to_string();
            let number = stdout.split(':').collect::<Vec<&str>>()[1].trim();
            let volume: f64 = number.parse::<f64>().unwrap();
            volume_sender.send_blocking(volume).unwrap();
            std::thread::sleep(Duration::from_millis(500));
        }
    });

    let monitors: Vec<Monitor> = get_monitors();
    let mut app_windows: Vec<ApplicationWindow> = Vec::new();
    let mut workspaces_list: Vec<Box> = Vec::new();
    let mut clocks: Vec<Label> = Vec::new();
    let mut volumes: Vec<Label> = Vec::new();

    // Create an ApplicationWindow for each monitor
    for m in monitors {
        let window_content = CenterBox::builder()
            .orientation(Orientation::Horizontal)
            .css_classes(["main-window"])
            .build();
        let section_start = Box::builder()
            .css_classes(["section"])
            .spacing(BAR_ITEM_SPACING)
            .build();
        let section_center = Box::builder()
            .css_classes(["section"])
            .spacing(BAR_ITEM_SPACING)
            .build();
        let section_end = Box::builder()
            .css_classes(["section"])
            .spacing(BAR_ITEM_SPACING)
            .build();
        let list = Box::builder().css_classes(["workspace-list"]).build();
        let clock = Label::builder().css_classes(["clock"]).build();
        let volume = Label::builder().css_classes(["clock"]).build();

        section_center.append(&list);
        section_end.append(&volume);
        section_end.append(&clock);

        window_content.set_start_widget(Some(&section_start));
        window_content.set_center_widget(Some(&section_center));
        window_content.set_end_widget(Some(&section_end));

        let app_window = ApplicationWindow::new(app);
        app_window.init_layer_shell();
        app_window.set_layer(Layer::Top);
        app_window.auto_exclusive_zone_enable();
        app_window.set_monitor(Some(&m));
        app_window.set_anchor(Edge::Top, true);
        app_window.set_default_size(m.geometry().width(), 0);
        app_window.set_title(Some(TITLE));
        app_window.set_child(Some(&window_content));
        app_window.set_focusable(true);
        app_window.add_css_class("main-window");

        app_windows.push(app_window);
        workspaces_list.push(list);
        clocks.push(clock);
        volumes.push(volume);
    }

    // Execute time thread
    glib::spawn_future_local(clone!(
        #[strong]
        clocks,
        async move {
            while let Ok(datetime) = time_receiver.recv().await {
                for c in &clocks {
                    let text = datetime.format(TIME_FORMAT).unwrap();
                    c.set_text(&text);
                }
            }
        }
    ));

    // Execute wpctl thread
    glib::spawn_future_local(clone!(
        #[strong]
        volumes,
        async move {
            while let Ok(volume) = volume_receiver.recv().await {
                if VERBOSE.load(Ordering::Relaxed) {
                    eprintln!("VOLUME RECEIVED: {volume}");
                }
                for v in &volumes {
                    let text = format!("  {}%", volume * 100.0);
                    v.set_text(&text)
                }
            }
        }
    ));

    // Execute niri messages thread
    glib::spawn_future_local(clone!(
        #[strong]
        workspaces_list,
        async move {
            while let Ok(msg) = receiver.recv().await {
                if VERBOSE.load(Ordering::Relaxed) {
                    eprintln!("MESSAGE RECEIVED: {msg:?}");
                }

                // Update app_state
                match msg {
                    Message::Event(event) => {
                        app_state.niri_state.apply_event(event);
                    }
                    Message::NiriState(niri_state) => {
                        app_state.niri_state = niri_state;
                    }
                }

                clear_workspaces_list(&workspaces_list);

                for workspace in &app_state.niri_state.workspaces {
                    let workspace_id = workspace.id;
                    let workspace_idx = workspace.idx;
                    let workspace_output = workspace.output.as_ref().unwrap();

                    let row_content =
                        make_workspace_content_box(workspace.is_focused);
                    let gesture = GestureClick::new();
                    gesture.connect_released(clone!(move |_, _, _, _| {
                        focus_workspace(workspace_id);
                    }));
                    row_content.add_controller(gesture);
                    let row_drop_target =
                        DropTarget::new(u64::static_type(), DragAction::MOVE);
                    row_drop_target.connect_drop(move |_, value, _, _| {
                        value.get::<u64>().is_ok_and(|wid| {
                            move_window_to_workspace(wid, workspace_id);
                            true
                        })
                    });
                    row_drop_target.connect_enter(move |dt, _, _| {
                        let the_box: Box =
                            dt.widget().unwrap().downcast().unwrap();
                        the_box.set_css_classes(&["workspace-row-drop-hover"]);
                        DragAction::NONE
                    });
                    row_drop_target.connect_leave(move |dt| {
                        let the_box: Box =
                            dt.widget().unwrap().downcast().unwrap();
                        the_box.set_css_classes(&["workspace-row-unfocused"]);
                    });
                    row_content.add_controller(row_drop_target);

                    // Make the button and icon for the window
                    for window in &app_state.niri_state.windows {
                        if let Some(id) = window.workspace_id
                            && id == workspace_id
                        {
                            let button =
                                make_app_icon_button(workspace, window);
                            let window_id = window.id;
                            button.connect_clicked(clone!(
                                #[strong]
                                window_id,
                                move |_| {
                                    focus_window(window_id);
                                }
                            ));

                            let drag_source = DragSource::builder()
                                .actions(DragAction::MOVE)
                                .button(0)
                                .content(&ContentProvider::for_value(
                                    &window_id.to_value(),
                                ))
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

                            let drop_target = DropTarget::new(
                                u64::static_type(),
                                DragAction::MOVE,
                            );
                            drop_target.connect_drop(move |_, value, _, _| {
                                value.get::<u64>().is_ok_and(|wid| {
                                    move_window_to_workspace(wid, workspace_id);
                                    true
                                })
                            });
                            button.add_controller(drop_target);

                            row_content.append(&button);
                        }
                    }
                    // Append the workspace row to the correct list
                    for list in &workspaces_list {
                        let connector = list
                            .display()
                            .monitor_at_surface(
                                &list.native().unwrap().surface().unwrap(),
                            )
                            .unwrap()
                            .connector()
                            .unwrap()
                            .to_string();
                        let output = workspace.output.as_ref().unwrap();
                        if connector == *output {
                            let middle_row = make_middle_row_content_box();
                            let middle_row_drop_target = DropTarget::new(
                                u64::static_type(),
                                DragAction::MOVE,
                            );
                            middle_row_drop_target.connect_drop(clone!(
                                #[strong]
                                workspace_output,
                                move |_, value, _, _| {
                                    value.get::<u64>().is_ok_and(|wid| {
                                        move_window_between_workspaces(
                                            wid,
                                            workspace_idx,
                                            &workspace_output,
                                        );
                                        true
                                    })
                                },
                            ));
                            middle_row_drop_target.connect_enter(
                                move |dt, _, _| {
                                    let the_box: Box = dt
                                        .widget()
                                        .unwrap()
                                        .downcast()
                                        .unwrap();
                                    the_box.set_css_classes(&[
                                        "middle-row-drop-hover",
                                    ]);
                                    DragAction::NONE
                                },
                            );
                            middle_row_drop_target.connect_leave(move |dt| {
                                let the_box: Box =
                                    dt.widget().unwrap().downcast().unwrap();
                                the_box.set_css_classes(&["middle-row"]);
                            });

                            middle_row.add_controller(middle_row_drop_target);
                            list.append(&middle_row);
                            list.append(&row_content);
                        }
                    }
                }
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
    fn apply_event(&mut self, event: Event) {
        use Event as E;
        match event {
            E::WorkspacesChanged { workspaces } => {
                self.workspaces = workspaces;
            }
            E::WorkspaceActivated { id, focused } => {
                for w in &mut self.workspaces {
                    if w.is_active {
                        w.is_active = false;
                        if focused {
                            w.is_focused = false;
                        }
                    }
                }
                for w in &mut self.workspaces {
                    if w.id == id {
                        w.is_active = true;
                        w.is_focused = focused;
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
            E::WindowFocusChanged {
                id: Some(window_id),
            } => {
                for w in &mut self.windows {
                    w.is_focused = false;
                    if w.id == window_id {
                        w.is_focused = true;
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
    }
}

fn make_tooltip(
    workspace_idx: u8,
    workspace_name: Option<&str>,
    app_id: &str,
    app_title: Option<&str>,
) -> String {
    let mut tooltip = String::new();
    tooltip.push_str(&workspace_idx.to_string());
    tooltip.push_str(" : ");
    tooltip.push_str(workspace_name.unwrap_or(""));
    tooltip.push('\n');
    tooltip.push_str(app_id);
    tooltip.push('\n');
    tooltip.push_str(app_title.unwrap_or(""));
    tooltip
}

fn clear_workspaces_list(lists: &[Box]) {
    for list in lists {
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
    }
}

fn make_workspace_content_box(focused: bool) -> Box {
    let css_class = if focused {
        "workspace-row-focused"
    } else {
        "workspace-row-unfocused"
    };
    Box::builder()
        .orientation(Orientation::Horizontal)
        .spacing(0)
        .css_classes([css_class])
        .width_request(WORKSPACE_WIDTH)
        .build()
}

fn make_middle_row_content_box() -> Box {
    Box::builder()
        .orientation(Orientation::Horizontal)
        .spacing(0)
        .css_classes(["middle-row"])
        .width_request(MIDDLE_WORKSPACE_WIDTH)
        .build()
}

fn make_app_icon_button(workspace: &Workspace, window: &Window) -> Button {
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
    Button::builder()
        .css_classes([css_class])
        .child(
            &Image::builder()
                .icon_name(window.app_id.as_deref().unwrap_or(""))
                .icon_size(gtk::IconSize::Large)
                .tooltip_text(tooltip)
                .build(),
        )
        .build()
}

fn move_window_to_workspace(window_id: u64, workspace_id: u64) {
    socket::Socket::connect()
        .unwrap()
        .send(Request::Action(Action::MoveWindowToWorkspace {
            window_id: Some(window_id),
            reference: WorkspaceReferenceArg::Id(workspace_id),
            focus: false,
        }))
        .unwrap()
        .unwrap();
}

fn move_window_to_workspace_name(window_id: u64, workspace_name: &str) {
    socket::Socket::connect()
        .unwrap()
        .send(Request::Action(Action::MoveWindowToWorkspace {
            window_id: Some(window_id),
            reference: WorkspaceReferenceArg::Name(workspace_name.to_string()),
            focus: false,
        }))
        .unwrap()
        .unwrap();
}

fn name_last_workspace(output: &str) {
    let id = get_last_workspace_id(output);

    socket::Socket::connect()
        .unwrap()
        .send(Request::Action(Action::SetWorkspaceName {
            name: TEMP_WORK_NAME.to_string(),
            workspace: Some(WorkspaceReferenceArg::Id(id)),
        }))
        .unwrap()
        .unwrap();
}

/// Moves the window to a new workspace above the one specified.
fn move_window_between_workspaces(
    window_id: u64,
    desination_index: u8,
    workspace_output: &str,
) {
    let desination_idx = desination_index as usize;
    name_last_workspace(workspace_output);

    socket::Socket::connect()
        .unwrap()
        .send(Request::Action(Action::MoveWorkspaceToIndex {
            index: desination_idx,
            reference: Some(WorkspaceReferenceArg::Name(
                TEMP_WORK_NAME.to_string(),
            )),
        }))
        .unwrap()
        .unwrap();

    move_window_to_workspace_name(window_id, TEMP_WORK_NAME);
    unset_temp_workspace_name();
}

fn unset_temp_workspace_name() {
    socket::Socket::connect()
        .unwrap()
        .send(Request::Action(Action::UnsetWorkspaceName {
            reference: Some(WorkspaceReferenceArg::Name(
                TEMP_WORK_NAME.to_string(),
            )),
        }))
        .unwrap()
        .unwrap();
}

/// Returns the id of the highest index workspace for the given output.
fn get_last_workspace_id(output: &str) -> u64 {
    let mut last_workspace_id: u64 = 0;
    let mut last_workspace_index: u8 = 0;
    if let Response::Workspaces(workspaces) = socket::Socket::connect()
        .unwrap()
        .send(Request::Workspaces)
        .unwrap()
        .unwrap()
    {
        for workspace in workspaces {
            if workspace.output.unwrap() == output
                && workspace.idx >= last_workspace_index
            {
                last_workspace_index = workspace.idx;
                last_workspace_id = workspace.id;
            }
        }
    }
    last_workspace_id
}

fn focus_window(window_id: u64) {
    socket::Socket::connect()
        .unwrap()
        .send(Request::Action(Action::FocusWindow { id: window_id }))
        .unwrap()
        .unwrap();
}

fn focus_workspace(workspace_id: u64) {
    socket::Socket::connect()
        .unwrap()
        .send(Request::Action(Action::FocusWorkspace {
            reference: WorkspaceReferenceArg::Id(workspace_id),
        }))
        .unwrap()
        .unwrap();
}

fn load_css() {
    // Load the CSS file and add it to the provider
    let provider = CssProvider::new();
    provider.load_from_string(include_str!("style.css"));

    // Add the provider to the default screen
    gtk::style_context_add_provider_for_display(
        &Display::default().unwrap(),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

fn get_monitors() -> Vec<Monitor> {
    let mut monitors: Vec<Monitor> = Vec::new();
    let display_monitors = Display::default().unwrap().monitors();

    for result in &display_monitors {
        let monitor: Monitor = result.unwrap().downcast().unwrap();
        monitors.push(monitor);
    }

    monitors
}

#[derive(Debug, Clone)]
enum Message {
    Event(Event),
    NiriState(NiriState),
}

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
pub struct Args {
    /// Print verbose output
    #[arg(short, long)]
    pub verbose: bool,
}
