use super::{
    Animation, Bitmap, CardMedia,
    image_source::{LARGE, THUMBNAIL},
};
use block2::RcBlock;
use futures_lite::future;
use gpui::{
    App, AsyncApp, BackgroundExecutor, Context, ObjectFit, RenderImage, StyledImage, Task, Window,
    img, prelude::*,
};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{
    NSWindow, NSWindowDidChangeOcclusionStateNotification, NSWindowDidDeminiaturizeNotification,
    NSWindowDidMiniaturizeNotification, NSWindowOcclusionState, NSWindowWillCloseNotification,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNotificationName, NSObjectProtocol,
};
use std::{ptr::NonNull, sync::Arc, time::Duration};

#[link(name = "Accessibility", kind = "framework")]
unsafe extern "C" {
    fn AXAnimatedImagesEnabled() -> objc2::runtime::Bool;
    static AXAnimatedImagesEnabledDidChangeNotification: &'static NSNotificationName;
}

struct Visibility {
    window: Option<Retained<NSWindow>>,
    observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    changes: async_channel::Receiver<()>,
    hover: bool,
}

impl Visibility {
    fn new(window: Option<Retained<NSWindow>>, hover: bool) -> Self {
        let (sender, changes) = async_channel::bounded(1);
        let callback = RcBlock::new(move |_: NonNull<NSNotification>| {
            let _ = sender.try_send(());
        });
        let center = NSNotificationCenter::defaultCenter();
        let mut observers = Vec::new();
        if let Some(window) = &window {
            // SAFETY: Observers only signal the foreground task. They are unregistered in Drop.
            unsafe {
                for name in [
                    NSWindowDidChangeOcclusionStateNotification,
                    NSWindowDidMiniaturizeNotification,
                    NSWindowDidDeminiaturizeNotification,
                    NSWindowWillCloseNotification,
                ] {
                    observers.push(center.addObserverForName_object_queue_usingBlock(
                        Some(name),
                        Some(window),
                        None,
                        &callback,
                    ));
                }
                if hover {
                    observers.push(center.addObserverForName_object_queue_usingBlock(
                        Some(AXAnimatedImagesEnabledDidChangeNotification),
                        None,
                        None,
                        &callback,
                    ));
                }
            }
        }
        Self {
            window,
            observers,
            changes,
            hover,
        }
    }

    fn visible(&self) -> bool {
        let Some(window) = &self.window else {
            return true;
        };
        window.isVisible()
            && !window.isMiniaturized()
            && window
                .occlusionState()
                .contains(NSWindowOcclusionState::Visible)
            && (!self.hover || unsafe { AXAnimatedImagesEnabled().as_bool() })
    }

    async fn wait_for(&self, visible: bool) {
        while self.visible() != visible {
            if self.changes.recv().await.is_err() {
                return std::future::pending().await;
            }
        }
    }
}

impl Drop for Visibility {
    fn drop(&mut self) {
        let center = NSNotificationCenter::defaultCenter();
        for observer in &self.observers {
            // SAFETY: The token belongs to this center and is still retained.
            unsafe { center.removeObserver((**observer).as_ref()) };
        }
    }
}

// Each iteration moves the source to one background job. Decode the next frame
// during the current delay, keeping at most one pending frame per visible player.
async fn frames<T: Send + 'static>(
    animation: Arc<Animation>,
    hover: bool,
    executor: &BackgroundExecutor,
    convert: impl Fn(Bitmap) -> Option<T> + Copy + Send + 'static,
    mut display: impl FnMut(T) -> bool,
) {
    if hover {
        executor.timer(Duration::from_secs(1)).await;
    }
    let Some(mut source) = executor
        .spawn(async move { objc2::rc::autoreleasepool(|_| animation.open()) })
        .await
    else {
        return;
    };
    let edge = if hover { THUMBNAIL } else { LARGE };
    let mut timer = Task::ready(());
    loop {
        let decoded = executor
            .spawn(async move {
                objc2::rc::autoreleasepool(|_| {
                    let (image, delay, _) = source.next(edge)?;
                    Some((source, convert(image)?, delay))
                })
            })
            .await;
        let Some((next, frame, delay)) = decoded else {
            return;
        };
        timer.await;
        if !display(frame) {
            return;
        }
        timer = executor.timer(delay);
        source = next;
    }
}

pub(crate) fn play<T: Send + 'static>(
    animation: Arc<Animation>,
    window: Option<Retained<NSWindow>>,
    hover: bool,
    app: &mut App,
    convert: impl Fn(Bitmap) -> Option<T> + Copy + Send + 'static,
    mut display: impl FnMut(Option<T>, &mut AsyncApp) -> bool + 'static,
) -> Task<()> {
    let visibility = Visibility::new(window, hover);
    app.spawn(async move |cx| {
        let executor = cx.background_executor().clone();
        loop {
            visibility.wait_for(true).await;
            let stopped = future::or(
                async {
                    visibility.wait_for(false).await;
                    false
                },
                async {
                    frames(animation.clone(), hover, &executor, convert, |frame| {
                        display(Some(frame), cx)
                    })
                    .await;
                    true
                },
            )
            .await;
            if !display(None, cx) || stopped {
                break;
            }
        }
    })
}

pub(super) struct Player {
    pub(super) frame: Option<Arc<RenderImage>>,
    _playback: Task<()>,
}

#[derive(gpui::IntoElement)]
pub(crate) struct PreviewImage {
    poster: Arc<RenderImage>,
    animation: Option<Arc<Animation>>,
    hover: bool,
}

impl CardMedia {
    pub(crate) fn preview_image(&self, hovered: bool, large: bool) -> Option<PreviewImage> {
        Some(PreviewImage {
            poster: self.thumbnail.clone()?,
            animation: self.animation.clone().filter(|_| hovered || large),
            hover: !large,
        })
    }
}

impl RenderOnce for PreviewImage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut image = self.poster;
        if let Some(animation) = self.animation {
            // Removing this element (including a hover exit) cancels its timer and decoder.
            let player = window.use_keyed_state(
                ("animation", image.id.0),
                cx,
                |window, cx: &mut Context<Player>| {
                    #[cfg(not(test))]
                    let native = crate::Platform::window(window).ok();
                    #[cfg(test)]
                    let native = {
                        let _ = window;
                        None
                    };
                    let weak = cx.weak_entity();
                    cx.on_release(|player, cx| {
                        if let Some(frame) = player.frame.take() {
                            cx.drop_image(frame, None);
                        }
                    })
                    .detach();
                    let task = play(
                        animation,
                        native,
                        self.hover,
                        cx,
                        |bitmap| bitmap.render(),
                        move |image, cx| {
                            weak.update(cx, |player, cx| {
                                if let Some(old) = player.frame.take() {
                                    cx.drop_image(old, None);
                                }
                                player.frame = image;
                                cx.notify();
                            })
                            .is_ok()
                        },
                    );
                    Player {
                        frame: None,
                        _playback: task,
                    }
                },
            );
            if let Some(frame) = &player.read(cx).frame {
                image = frame.clone();
            }
        }
        img(image).size_full().object_fit(ObjectFit::Contain)
    }
}
