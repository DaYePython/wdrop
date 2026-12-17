use super::*;
use block2::RcBlock;
use objc2_foundation::{NSDictionary, NSError, NSOperationQueue};
use std::{ptr::NonNull, sync::Arc};

pub struct PromiseBatch {
    pub directory: Arc<tempfile::TempDir>,
    pub finished: async_channel::Receiver<PromiseDelivery>,
    ready: async_channel::Sender<PromiseDelivery>,
    providers: RefCell<Vec<Provider>>,
}

pub struct PromiseDelivery {
    pub paths: Vec<PathBuf>,
    pub incomplete: bool,
}

struct Provider {
    expected: usize,
    received: usize,
    paths: Vec<PathBuf>,
}

impl PromiseBatch {
    pub(super) fn new(counts: &[usize]) -> std::io::Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("wdrop-promise-")
            .tempdir()?;
        let providers = counts
            .iter()
            .map(|count| Provider {
                expected: (*count).max(1),
                received: 0,
                paths: Vec::new(),
            })
            .collect();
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
        if providers[index].received >= providers[index].expected {
            return;
        }
        providers[index].received += 1;
        let root = self.directory.path();
        if let Some(path) = path
            && let (Ok(parent), Ok(actual)) = (root.canonicalize(), path.canonicalize())
            && actual.parent() == Some(parent.as_path())
            && path.symlink_metadata().is_ok_and(|meta| !meta.is_symlink())
            && !providers.iter().any(|p| p.paths.contains(&actual))
        {
            providers[index].paths.push(actual);
        }
        if providers.iter().all(|p| p.received == p.expected) {
            let incomplete = providers.iter().any(|p| p.paths.len() != p.expected);
            let paths: Vec<_> = providers
                .iter_mut()
                .flat_map(|p| std::mem::take(&mut p.paths))
                .collect();
            let _ = self.ready.try_send(PromiseDelivery { incomplete, paths });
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
        // AppKit requires all receivers in one drag to share a destination.
        let destination = NSURL::from_directory_path(batch.directory.path())
            .ok_or(std::io::ErrorKind::InvalidInput)?;
        for (index, receiver) in receivers.into_iter().enumerate() {
            let state = batch.clone();
            let reader = RcBlock::new(move |url: NonNull<NSURL>, error: *mut NSError| {
                // SAFETY: AppKit lends the URL for the duration of a successful callback.
                let path = if error.is_null() {
                    unsafe { url.as_ref() }.to_file_path()
                } else {
                    None
                };
                state.deliver(index, path);
            });
            // SAFETY: The main queue serializes the callbacks with this registration loop.
            unsafe {
                receiver.receivePromisedFilesAtDestination_options_operationQueue_reader(
                    &destination,
                    &NSDictionary::new(),
                    &NSOperationQueue::mainQueue(),
                    &reader,
                );
            }
            // Legacy providers may list a type just once for several files.
            let names = receiver.fileNames().len();
            if names > 0 {
                batch.providers.borrow_mut()[index].expected = names;
            }
        }
        Ok(batch)
    }
}
