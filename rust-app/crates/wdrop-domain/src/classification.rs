#[derive(Clone, Debug, PartialEq)]
pub struct ClassificationDecision {
    pub choice: String,
    pub confidence: f64,
    pub model: Option<String>,
    pub tokens: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassificationScope {
    /// Clipboard, Shelf, Library start timestamps. `None` disables that zone.
    pub since: [Option<f64>; 3],
    pub ignored_apps: Vec<String>,
    pub excerpt_length: usize,
    pub epoch: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassificationPlan {
    pub ids: Vec<Vec<u8>>,
    pub estimate: usize,
    pub redo: bool,
    pub scope: ClassificationScope,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClassificationUsage {
    pub requests: i64,
    pub input_tokens: i64,
    pub unreported_requests: i64,
}
