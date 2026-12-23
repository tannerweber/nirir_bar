use crate::niri_util::{
    focus_window, focus_workspace, move_window_between_workspaces,
    move_window_to_workspace,
};
use glib::clone;
use gtk::gdk::{self, ContentProvider, DragAction, prelude::*};
use gtk::{
    Align, Box, Button, DragSource, DropTarget, GestureClick, IconLookupFlags,
    IconTheme, Image, Label, Orientation, Popover, TextDirection, glib,
    prelude::*,
};
use niri_ipc::{Window, Workspace};
use std::process::Command;

const WORKSPACE_HEIGHT: i32 = 25;

pub fn make_tooltip(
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

pub fn make_workspace_content_box(active: bool, workspace_id: u64) -> Box {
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

pub fn make_middle_row_content_box(height: i32, idx: u8, output: &str) -> Box {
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

pub fn make_app_icon_button(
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

pub fn make_quit_button() -> Button {
    let label = Label::new(Some("Quit"));
    let wrapper = Box::builder().build();
    wrapper.append(&label);
    Button::builder()
        .css_classes(["quit-button"])
        .child(&wrapper)
        .build()
}

pub fn make_app_launcher_button(command: Option<&str>) -> Option<Box> {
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

pub fn make_home_button(focused: bool, last_workspace_id: u64) -> Box {
    let css_class = if focused {
        "home-button-focused"
    } else {
        "home-button-unfocused"
    };
    let button = Button::builder()
        .css_classes([css_class])
        .child(
            &Image::builder()
                .icon_name("go-home-symbolic")
                .css_classes(["home-button-icon"])
                .icon_size(gtk::IconSize::Large)
                .tooltip_text("Go Home")
                .build(),
        )
        .build();
    button.connect_clicked(move |_| {
        #[allow(clippy::unwrap_used)]
        let _ = focus_workspace(last_workspace_id);
    });
    let wrapper = Box::builder()
        .css_classes(["wrapper"])
        .halign(Align::Center)
        .build();
    wrapper.append(&button);

    wrapper
}

fn spawn_app_launcher(command: &str) {
    let _ = Command::new("sh").args(["-c", command]).spawn();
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
