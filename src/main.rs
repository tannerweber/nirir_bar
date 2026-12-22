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
    socket,
};
use std::cell::RefCell;
use std::process::Command;

const APP_ID: &str = "com.github.tannerweber.nirir_bar";
const TITLE: &str = "Nirir Bar";
const WORKSPACE_HEIGHT: i32 = 25;
const DEFAULT_WORKSPACE_GAP: i32 = 25;
const DEFAULT_APP_LAUNCHER_BUTTON_COLOR: &str = "bbbbdd";
const DEFAULT_HOME_BUTTON_COLOR: &str = DEFAULT_APP_LAUNCHER_BUTTON_COLOR;
const DEFAULT_PRIMARY_BG_COLOR: &str = "181815";
const TEMP_WORK_NAME: &str = "NIRIR_TEMP_WORKSPACE";
const BAR_ITEM_SPACING: i32 = 5;

fn main() -> glib::ExitCode {
    let args = Args::parse();
    let args_copy = args.clone();
    let app = Application::builder().application_id(APP_ID).build();
    app.connect_startup(move |_| load_css(args_copy.clone()));
    app.connect_activate(move |app| build_ui(app, args.clone()));
    app.run_with_args(&Vec::<String>::new())
}

#[derive(Debug, Clone, Default)]
struct AppState {
    niri: NiriState,
}

fn build_ui(app: &Application, args: Args) {
    let args = RefCell::new(args);
    let mut app_state = AppState::default();
    let theme = IconTheme::for_display(&Display::default().unwrap());

    let (niri_sender, niri_receiver) = bounded::<Message>(1);
    gio::spawn_blocking(move || niri_event_sender(niri_sender));

    // Store references to widgets
    let monitors: Vec<Monitor> = get_monitors();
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

        section_center.append(&list);

        if let Some(command) = args.borrow().app_launcher_command.clone() {
            add_button.connect_clicked(move |_| {
                spawn_app_launcher(&command);
            });
            section_center.append(&add_button_wrapper);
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
            let mut popovers: Vec<Popover> = Vec::new();
            while let Ok(msg) = niri_receiver.recv().await {
                if args.borrow().verbose {
                    eprintln!("MESSAGE RECEIVED: {msg:?}");
                }

                // Update app_state
                match msg {
                    Message::Event(event) => {
                        app_state.niri.apply_event(event);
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
                        let output = get_output(list);
                        let active =
                            app_state.niri.is_last_workspace_active(&output);
                        let home_button = make_home_button(active);
                        home_button.connect_clicked(move |_| {
                            let id = get_last_workspace_id(&output);
                            focus_workspace(id);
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
                    let workspace_output = workspace.output.as_ref().unwrap();
                    let row_content =
                        make_workspace_content_box(workspace_is_active);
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
                        if workspace_is_active {
                            the_box.set_css_classes(&["workspace-row-active"]);
                        } else {
                            the_box
                                .set_css_classes(&["workspace-row-inactive"]);
                        }
                    });
                    row_content.add_controller(row_drop_target);

                    // Make the widget for the windows on this workspace
                    for window in &app_state.niri.windows {
                        let window_procid = window.pid.unwrap();
                        if let Some(id) = window.workspace_id
                            && id == workspace_id
                        {
                            // Focus window on click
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

                            // Drag app icons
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

                            // Move app icons to a new workspace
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

                            // Quit button popover
                            let quit_button = make_quit_button();
                            quit_button.connect_clicked(clone!(
                                #[strong]
                                window_procid,
                                move |_| {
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
                            popover_gesture.connect_released(clone!(
                                move |_, _, _, _| {
                                    popover.popup();
                                }
                            ));
                            button.add_controller(popover_gesture);

                            row_content.append(&button);
                        }
                    }

                    // Append the workspace row to the correct list
                    for list in &workspaces_lists {
                        let list_widget_output = get_output(list);
                        let ws_output = workspace.output.as_ref().unwrap();

                        // Check if the workspace is on this output
                        if *ws_output == list_widget_output {
                            let middle_row = make_middle_row_content_box(
                                args.borrow().workspace_gap,
                            );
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
                let mut newly_activated_output = None;
                for w in &mut self.workspaces {
                    w.is_focused = !focused;
                    if w.id == id {
                        newly_activated_output = w.output.clone();
                        w.is_active = true;
                        w.is_focused = focused;
                    }
                }
                if let Some(output) = newly_activated_output {
                    for w in &mut self.workspaces {
                        if *w.output.as_ref().unwrap() == output && w.id != id {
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

        let mut count: u64 = 0;
        for w in &self.windows {
            if w.is_focused {
                count += 1;
            }
        }
        assert!(count <= 1, "Niri event handling logic is incorrect");
    }

    fn is_last_workspace_active(&self, output: &str) -> bool {
        let id = get_last_workspace_id(output);
        for w in &self.workspaces {
            if w.id == id {
                return w.is_active;
            }
        }
        false
    }
}

fn niri_event_sender(sender: Sender<Message>) {
    let mut niri_state = NiriState::default();
    let mut niri_socket = socket::Socket::connect().unwrap();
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

fn make_workspace_content_box(active: bool) -> Box {
    let css_class = if active {
        "workspace-row-active"
    } else {
        "workspace-row-inactive"
    };
    Box::builder()
        .orientation(Orientation::Vertical)
        .spacing(0)
        .css_classes([css_class])
        .height_request(WORKSPACE_HEIGHT)
        .build()
}

fn make_middle_row_content_box(height: i32) -> Box {
    Box::builder()
        .spacing(0)
        .css_classes(["middle-row"])
        .height_request(height)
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

fn make_quit_button() -> Button {
    let label = Label::new(Some("Quit"));
    let wrapper = Box::builder().build();
    wrapper.append(&label);
    Button::builder()
        .css_classes(["quit-button"])
        .child(&wrapper)
        .build()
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

fn get_output(w: &impl IsA<Widget>) -> String {
    w.display()
        .monitor_at_surface(&w.native().unwrap().surface().unwrap())
        .unwrap()
        .connector()
        .unwrap()
        .to_string()
}

fn spawn_app_launcher(command: &str) {
    let _ = Command::new("sh").args(["-c", command]).spawn();
}

fn load_css(args: Args) {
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

#[derive(Parser, Debug, Clone)]
#[command(version, about, long_about = None)]
pub struct Args {
    /// Print verbose output
    #[arg(short, long)]
    pub verbose: bool,

    /// Change the margin if there are other surfaces on the top layer
    #[arg(long, default_value_t = 0)]
    pub margin_vertical: i32,

    /// Vertical distance between workspaces,
    /// make larger for easier drag & drop or to emphasize workspace grouping
    #[arg(long, default_value_t = DEFAULT_WORKSPACE_GAP)]
    pub workspace_gap: i32,

    /// The command that will be run with `sh` when the app launcher button
    /// is pressed
    #[arg(long)]
    pub app_launcher_command: Option<String>,

    /// Disable the home button
    #[arg(long)]
    pub no_home_button: bool,

    /// The hex color of the button to spawn the app launcher
    #[arg(long,
        default_value_t = DEFAULT_APP_LAUNCHER_BUTTON_COLOR.to_string(),
        value_parser = hex_color_string,
    )]
    pub app_launcher_button_color: String,

    /// The hex color of the bar background
    #[arg(long,
        default_value_t = DEFAULT_PRIMARY_BG_COLOR.to_string(),
        value_parser = hex_color_string,
    )]
    pub primary_bg_color: String,

    /// The hex color of the home button
    #[arg(long,
        default_value_t = DEFAULT_HOME_BUTTON_COLOR.to_string(),
        value_parser = hex_color_string,
    )]
    pub home_button_color: String,
}

fn hex_color_string(s: &str) -> Result<String, String> {
    if s.chars().count() != 6 && s.chars().count() != 3 {
        return Err(format!("Hex value `{s}` length should be 6 or 3 digits"));
    }
    if !s.is_ascii() {
        return Err(format!("Hex value `{s}` contains invalid characters"));
    }
    for c in s.chars() {
        if !c.is_ascii_hexdigit() {
            return Err(format!(
                "Hex value `{s}` characters are not hex digits"
            ));
        }
    }
    Ok(s.to_string())
}
