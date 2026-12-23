use std::boxed;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    AsyncChannelSend(boxed::Box<dyn std::error::Error + Send>),
    DowncastLogic,
    FailedToGetDisplay,
    FailedToGetWidgetOutput,
    Io(std::io::Error),
    Niri(String),
    NiriCommunication,
    NiriIpcUnexpectedResponse,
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
            Self::NiriIpcUnexpectedResponse => {
                write!(f, "Unexpected reponse from niri error")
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
