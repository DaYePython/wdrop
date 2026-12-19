use objc2::{AnyThread, rc::autoreleasepool};
use objc2_foundation::{NSArray, NSData, NSDictionary};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequest};

pub struct TextRecognizer;

impl TextRecognizer {
    pub fn new() -> Option<Self> {
        Some(Self)
    }

    pub fn recognize(&self, data: &[u8]) -> Option<String> {
        autoreleasepool(|_| {
            let handler = VNImageRequestHandler::initWithData_options(
                VNImageRequestHandler::alloc(),
                &NSData::with_bytes(data),
                &NSDictionary::new(),
            );
            let request = VNRecognizeTextRequest::new();
            request.setAutomaticallyDetectsLanguage(true);
            let requests = NSArray::<VNRequest>::from_slice(&[&request]);
            handler.performRequests_error(&requests).ok()?;
            let lines = request
                .results()?
                .iter()
                .filter_map(|observation| {
                    Some(
                        observation
                            .topCandidates(1)
                            .firstObject()?
                            .string()
                            .to_string(),
                    )
                })
                .collect::<Vec<_>>();
            Some(lines.join("\n"))
        })
    }
}
