use super::{
    device::console::{ConsoleError, graphical},
    device::input::{self, InputError},
    login::{self, LoginError},
};
use crate::ipc::{ScreenSession, SessionId};

#[derive(Debug, thiserror::Error)]
pub enum AttentionError {
    #[error("read which session is on the screen")]
    Showing(#[from] LoginError),
    #[error("session {session} is no longer on the screen")]
    Left { session: SessionId },
    #[error("look at the console before pressing Ctrl, Alt and Delete")]
    Console(#[from] ConsoleError),
    #[error("Ctrl, Alt and Delete would restart the computer from the text console")]
    TextConsole,
    #[error("press Ctrl, Alt and Delete")]
    Press(#[from] InputError),
}

#[derive(Clone, Copy, Debug)]
pub struct Attention;

impl crate::platform::Attention for Attention {
    type Error = AttentionError;

    fn send(&mut self, session: &ScreenSession) -> Result<(), AttentionError> {
        if login::showing()? != session.id {
            return Err(AttentionError::Left {
                session: session.id.clone(),
            });
        }
        if !graphical()? {
            return Err(AttentionError::TextConsole);
        }
        Ok(input::attention()?)
    }
}
