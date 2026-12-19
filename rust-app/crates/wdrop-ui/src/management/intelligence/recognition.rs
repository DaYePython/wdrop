use gpui::{App, AppContext, Global};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};
use wdrop_persistence::{DatabaseWriter, LocalTextRecognizer};
use wdrop_platform::{CAPABILITIES, TextRecognizer};

struct LocalEngine(TextRecognizer);

struct Unavailable(Option<PathBuf>);
impl Global for Unavailable {}

pub(crate) fn recognition_unavailable(cx: &App) -> bool {
    cx.try_global::<Unavailable>()
        .is_some_and(|state| state.0.is_some())
}

pub(crate) fn retry_recognition(cx: &mut App) {
    if recognition_unavailable(cx)
        && let Some(path) = cx.global_mut::<Unavailable>().0.take()
    {
        start(path, cx);
    }
}

impl LocalTextRecognizer for LocalEngine {
    fn is_available(&self) -> bool {
        true
    }

    fn recognize(&self, path: &Path, bytes: Option<&[u8]>) -> Option<String> {
        if let Some(data) = bytes {
            return self.0.recognize(data);
        }
        let mut data = Vec::new();
        File::open(path)
            .ok()?
            .take(64 * 1024 * 1024)
            .read_to_end(&mut data)
            .ok()?;
        self.0.recognize(&data)
    }
}

pub(super) fn start(database: PathBuf, cx: &mut App) {
    if !CAPABILITIES.text_recognition.available() {
        return;
    }
    cx.spawn(async move |cx| {
        let Some(mut engine) = cx
            .background_spawn(async { TextRecognizer::new().map(LocalEngine) })
            .await
        else {
            let _ = cx.update(|app| {
                app.set_global(Unavailable(Some(database)));
                app.refresh_windows();
            });
            return;
        };
        loop {
            let path = database.clone();
            let (returned, processed) = cx
                .background_spawn(async move {
                    let count = DatabaseWriter::open(&path)
                        .and_then(|writer| writer.process_recognition_batch(&engine, 10));
                    (engine, count)
                })
                .await;
            engine = returned;
            let delay = match processed {
                Ok(0) => Duration::from_secs(4),
                Ok(_) => {
                    let _ = cx.update(App::refresh_windows);
                    Duration::from_millis(250)
                }
                Err(_) => Duration::from_secs(30),
            };
            cx.background_executor().timer(delay).await;
        }
    })
    .detach();
}
