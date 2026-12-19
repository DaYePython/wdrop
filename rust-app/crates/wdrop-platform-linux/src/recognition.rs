use std::{
    io::Write,
    process::{Command, Stdio},
};

pub struct TextRecognizer(String);

impl TextRecognizer {
    pub fn new() -> Option<Self> {
        let output = Command::new("tesseract")
            .arg("--list-langs")
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let available = String::from_utf8(output.stdout).ok()?;
        let languages = available
            .lines()
            .skip(1)
            .filter(|lang| !matches!(*lang, "osd" | "equ" | ""))
            .collect::<Vec<_>>();
        let mut selected = ["eng", "chi_sim", "chi_tra"]
            .into_iter()
            .filter(|lang| languages.contains(lang))
            .collect::<Vec<_>>();
        if selected.is_empty() {
            selected.push(*languages.first()?);
        }
        Some(Self(selected.join("+")))
    }

    pub fn recognize(&self, data: &[u8]) -> Option<String> {
        let mut child = Command::new("tesseract")
            .args(["stdin", "stdout", "-l", &self.0])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let written = child.stdin.take()?.write_all(data);
        let output = child.wait_with_output().ok()?;
        written.ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    }
}
