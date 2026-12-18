//! Background tasks run in their own session, off screen, while the foreground continues.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BgStatus {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BgTask {
    pub id: u64,
    pub title: String,
    pub status: BgStatus,
    pub result: Option<String>,
    /// The foreground agent has been told the result.
    pub delivered: bool,
}
