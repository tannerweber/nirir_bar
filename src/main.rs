mod cli;
mod error;
mod niri_util;
mod widget_makers;

use async_channel::bounded;
use clap::Parser;
use error::{Error, Result};
use glib::clone;
use gtk::gdk::{Display, Monitor, prelude::*};
use gtk::{
    Application, ApplicationWindow, Box, CenterBox, CssProvider, IconTheme,
    Orientation, Popover, Widget, gio, glib, prelude::*,
};
use gtk4_layer_shell::{Edge, Layer, LayerShell};
use niri_util::{Message, NiriState, niri_event_sender};
use std::cell::RefCell;
use widget_makers::{
    make_app_icon_button, make_app_launcher_button, make_home_button,
    make_middle_row_content_box, make_workspace_content_box,
};

const APP_ID: &str = "com.github.tannerweber.nirir_bar";
const TITLE: &str = "Nirir Bar";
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

#[allow(clippy::too_many_lines)]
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
                            let last_workspace_id = app_state
                                .niri
                                .get_last_workspace_id(&output)?;
                            let home_button =
                                make_home_button(active, last_workspace_id);
                            list.append(&home_button);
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
