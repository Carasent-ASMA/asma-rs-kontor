//! Image text recognition for attachment insights.
//!
//! On macOS the system Vision framework reads the image from memory, so no
//! temporary image file is written. Other operating systems report the same
//! present note as a machine without OCR support.

pub(crate) enum OcrOutcome {
    Lines(Vec<String>),
    #[cfg(not(target_os = "macos"))]
    Unavailable,
    Failed(String),
}

#[cfg(target_os = "macos")]
pub(crate) fn extract_image_text(bytes: &[u8]) -> OcrOutcome {
    use objc2::AnyThread as _;
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSData, NSDictionary};
    use objc2_vision::{
        VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
    };

    autoreleasepool(|_pool| {
        let data = NSData::with_bytes(bytes);
        let options = NSDictionary::new();
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &options,
        );
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        let request_super: objc2::rc::Retained<VNRequest> =
            request.clone().into_super().into_super();
        let requests = objc2_foundation::NSArray::from_retained_slice(&[request_super]);
        if let Err(error) = handler.performRequests_error(&requests) {
            let description = error.localizedDescription().to_string();
            return OcrOutcome::Failed(description);
        }
        // SAFETY: the request was created above as a VNRecognizeTextRequest and
        // only its own results accessor is used here.
        let Some(results) = request.results() else {
            return OcrOutcome::Lines(Vec::new());
        };
        let mut lines = Vec::new();
        for observation in results.to_vec() {
            let candidates = observation.topCandidates(1);
            if let Some(candidate) = candidates.to_vec().first() {
                lines.push(candidate.string().to_string());
            }
        }
        OcrOutcome::Lines(lines)
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn extract_image_text(_bytes: &[u8]) -> OcrOutcome {
    OcrOutcome::Unavailable
}
