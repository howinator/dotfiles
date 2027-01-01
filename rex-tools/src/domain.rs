use crate::{
    support::{field, App},
    V,
};
macro_rules! id {
    ($name:ident,$key:literal) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
        pub struct $name<'a>(pub &'a str);
        impl<'a> $name<'a> {
            pub fn read(v: &'a V) -> App<Self> {
                field(v, $key).map(Self)
            }
        }
    };
}
id!(TaskId, "id");
id!(ProjectId, "id");
id!(BlockId, "id");
id!(ThreadId, "thread");

#[derive(Clone, Copy)]
pub enum AgentStatus {
    Blocked,
    Error,
    Done,
    Working,
    Idle,
    Shell,
    Unknown,
}
pub struct AgentStyle {
    pub title: &'static str,
    pub color: u8,
    pub ansi: u8,
}
impl From<&str> for AgentStatus {
    fn from(s: &str) -> Self {
        match s {
            "blocked" => Self::Blocked,
            "error" => Self::Error,
            "done" => Self::Done,
            "working" => Self::Working,
            "idle" => Self::Idle,
            "shell" => Self::Shell,
            _ => Self::Unknown,
        }
    }
}
impl AgentStatus {
    pub fn presentation(self) -> AgentStyle {
        use crate::terminal::{ACCENT, ALERT, GOOD, MUTED, NOTE};
        let (title, color, ansi) = match self {
            Self::Blocked => ("Needs input", NOTE, 214),
            Self::Error => ("Error", ALERT, 203),
            Self::Done => ("New result", GOOD, 114),
            Self::Working => ("Working", ACCENT, 111),
            Self::Idle => ("Idle", MUTED, 245),
            Self::Shell => ("Shell", MUTED, 245),
            Self::Unknown => ("Unknown", MUTED, 245),
        };
        AgentStyle { title, color, ansi }
    }
    pub fn available_for_notice(self) -> bool {
        self.accepts_input(false)
    }
    pub fn accepts_input(self, allow_working: bool) -> bool {
        match self {
            Self::Idle | Self::Done => true,
            Self::Working => allow_working,
            Self::Blocked | Self::Shell | Self::Unknown | Self::Error => false,
        }
    }
}
