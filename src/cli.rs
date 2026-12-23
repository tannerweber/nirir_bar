use clap::Parser;

const D_WORKSPACE_GAP: i32 = 25;
const D_APP_LAUNCHER_BUTTON_COLOR: &str = "bbbbdd";
const D_HOME_BUTTON_COLOR: &str = D_APP_LAUNCHER_BUTTON_COLOR;
const D_PRIMARY_BG_COLOR: &str = "181815";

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
    #[arg(long, default_value_t = D_WORKSPACE_GAP)]
    pub workspace_gap: i32,

    /// The command that will be run with `sh -c` when the app launcher button
    /// is pressed
    #[arg(long)]
    pub app_launcher_command: Option<String>,

    /// Disable the home button
    #[arg(long)]
    pub no_home_button: bool,

    /// The hex color of the button to spawn the app launcher
    #[arg(long,
        default_value_t = D_APP_LAUNCHER_BUTTON_COLOR.to_string(),
        value_parser = hex_color_string,
    )]
    pub app_launcher_button_color: String,

    /// The hex color of the bar background
    #[arg(long,
        default_value_t = D_PRIMARY_BG_COLOR.to_string(),
        value_parser = hex_color_string,
    )]
    pub primary_bg_color: String,

    /// The hex color of the home button
    #[arg(long,
        default_value_t = D_HOME_BUTTON_COLOR.to_string(),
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
