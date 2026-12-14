use super::*;
use block2::RcBlock;
use objc2_foundation::{NSDictionary, NSError, NSOperationQueue};
use std::{ptr::NonNull, sync::Arc};

pub struct PromiseBatch {
    pub directory: Arc<tempfile::TempDir>,
    pub finished: async_channel::Receiver<Vec<PathBuf>>,
    ready: async_channel::Sender<Vec<PathBuf>>,
    providers: RefCell<Vec<Provider>>,
}

struct Provider {
    remaining: usize,
    paths: Vec<PathBuf>,
}

impl PromiseBatch {
    pub(super) fn new(counts: &[usize]) -> std::io::Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("wdrop-promise-")
            .tempdir()?;
        let mut providers = Vec::new();
        for (index, count) in counts.iter().enumerate() {
            std::fs::create_dir(directory.path().join(index.to_string()))?;
            providers.push(Provider {
                remaining: (*count).max(1),
                paths: Vec::new(),
            });
        }
        let (ready, finished) = async_channel::bounded(1);
        Ok(Self {
            directory: Arc::new(directory),
            finished,
            ready,
            providers: RefCell::new(providers),
        })
    }

    pub(super) fn deliver(&self, index: usize, path: Option<PathBuf>) {
        let mut providers = self.providers.borrow_mut();
        let provider = &mut providers[index];
        if provider.remaining == 0 {
            return;
        }
        provider.remaining -= 1;
        let root = self.directory.path().join(index.to_string());
        if let Some(path) = path
            && let (Ok(parent), Ok(actual)) = (root.canonicalize(), path.canonicalize())
            && actual.parent() == Some(parent.as_path())
            && path.symlink_metadata().is_ok_and(|meta| !meta.is_symlink())
            && !provider.paths.contains(&path)
        {
            provider.paths.push(path);
        }
        if providers.iter().all(|p| p.remaining == 0) {
            let _ = self.ready.try_send(
                providers
                    .iter_mut()
                    .flat_map(|p| std::mem::take(&mut p.paths))
                    .collect(),
            );
        }
    }

    pub(super) fn receive(
        receivers: Vec<Retained<NSFilePromiseReceiver>>,
    ) -> std::io::Result<Rc<Self>> {
        let counts = receivers
            .iter()
            .map(|r| r.fileTypes().len())
            .collect::<Vec<_>>();
        let batch = Rc::new(Self::new(&counts)?);
        for (index, receiver) in receivers.into_iter().enumerate() {
            let path = batch.directory.path().join(index.to_string());
            let destination =
                NSURL::from_directory_path(&path).ok_or(std::io::ErrorKind::InvalidInput)?;
            let state = batch.clone();
            let reader = RcBlock::new(move |url: NonNull<NSURL>, error: *mut NSError| {
                // AppKit calls this block on the main queue with a borrowed URL.
                let path = if error.is_null() {
                    unsafe { url.as_ref() }.to_file_path()
                } else {
                    None
                };
                state.deliver(index, path);
            });
            // SAFETY: The main queue serializes the callbacks. Each receiver
            // uses a distinct directory so like-named attachments cannot collide.
            unsafe {
                receiver.receivePromisedFilesAtDestination_options_operationQueue_reader(
                    &destination,
                    &NSDictionary::new(),
                    &NSOperationQueue::mainQueue(),
                    &reader,
                );
            }
        }
        Ok(batch)
    }
}
