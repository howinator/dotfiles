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
    pub rank: usize,
    pub color: u8,
    pub ansi: u8,
    pub group: &'static str,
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
        let (title, rank, color, ansi, group) = match self {
            Self::Blocked => ("Needs input", 0, NOTE, 214, "Needs attention"),
            Self::Error => ("Error", 1, ALERT, 203, "Needs attention"),
            Self::Done => ("New result", 2, GOOD, 114, "New results"),
            Self::Working => ("Working", 3, ACCENT, 111, "In progress"),
            Self::Idle => ("Idle", 4, MUTED, 245, "Other sessions"),
            Self::Shell => ("Shell", 5, MUTED, 245, "Other sessions"),
            Self::Unknown => ("Unknown", 6, MUTED, 245, "Other sessions"),
        };
        AgentStyle {
            title,
            rank,
            color,
            ansi,
            group,
        }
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
    pub fn priority(self, alert: bool) -> usize {
        match self.presentation().rank {
            n @ 0..=1 => n,
            _ if alert => 2,
            n => n + 1,
        }
    }
}
