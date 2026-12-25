use std::{
    io::Write,
    process::{Command, Stdio},
};
use wdrop_platform_api::ImageTextWord;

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
        self.run(data, false)
    }

    pub fn preview_words(
        &self,
        width: u32,
        height: u32,
        gray: Vec<u8>,
    ) -> Option<Vec<ImageTextWord>> {
        if width == 0 || height == 0 || gray.len() != width as usize * height as usize {
            return None;
        }
        let mut pgm = format!("P5\n{width} {height}\n255\n").into_bytes();
        pgm.extend(gray);
        let tsv = self.run(&pgm, true)?;
        let mut line = 0;
        let mut words = Vec::new();
        for row in tsv.lines().skip(1) {
            let fields = row.splitn(12, '\t').collect::<Vec<_>>();
            if fields[0] == "4" {
                line += 1;
            } else if fields[0] == "5" && fields.len() == 12 {
                words.push(ImageTextWord {
                    text: fields[11].to_owned(),
                    line,
                    left: fields[6].parse::<f32>().ok()? / width as f32,
                    top: fields[7].parse::<f32>().ok()? / height as f32,
                    width: fields[8].parse::<f32>().ok()? / width as f32,
                    height: fields[9].parse::<f32>().ok()? / height as f32,
                });
            }
        }
        Some(words)
    }

    fn run(&self, data: &[u8], positions: bool) -> Option<String> {
        let mut command = Command::new("tesseract");
        command.args(["stdin", "stdout", "-l", &self.0]);
        if positions {
            command.args(["-c", "tessedit_create_tsv=1"]);
        }
        let mut child = command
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
