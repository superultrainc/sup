//! Draws SVGs with WebKit, so badges look as they do on github.com. It runs in processes of its own,
//! which end when the painter is dropped.

use std::cell::Cell;
use std::ffi::{CString, c_char, c_int, c_void};

use anyhow::{Result, anyhow};
use block2::RcBlock;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{class, msg_send};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSNumber, NSString};

pub struct Drawn {
    /// Its size in points, and the PNG's pixels for each.
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub png: Vec<u8>,
}

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
}

// An SVG in an `img` can't run scripts or load anything, here as on a page.
const DRAW: &str = "
const i = new Image();
i.src = 'data:image/svg+xml;base64,' + svg;
await i.decode();
const w = i.naturalWidth, h = i.naturalHeight, s = Math.min(1280 / w, 1280 / h, 2);
const c = document.createElement('canvas');
c.width = Math.max(1, Math.round(w * s));
c.height = Math.max(1, Math.round(h * s));
c.getContext('2d').drawImage(i, 0, 0, c.width, c.height);
return [w, h, s, c.toDataURL('image/png').slice(22)];";

pub struct Painter(Retained<AnyObject>);

impl Painter {
    /// Main thread only.
    pub fn new() -> Option<Self> {
        // Linked, it would load at every launch.
        let path = CString::new("/System/Library/Frameworks/WebKit.framework/WebKit").ok()?;
        // SAFETY: the classes and selectors are WebKit's documented ones, on the main thread.
        unsafe {
            if dlopen(path.as_ptr(), 1).is_null() {
                return None;
            }
            let config: Retained<AnyObject> =
                msg_send![AnyClass::get(c"WKWebViewConfiguration")?, new];
            let store: Retained<AnyObject> = msg_send![
                AnyClass::get(c"WKWebsiteDataStore")?,
                nonPersistentDataStore
            ];
            let _: () = msg_send![&config, setWebsiteDataStore: &*store];
            let view: Allocated<AnyObject> = msg_send![AnyClass::get(c"WKWebView")?, alloc];
            let frame = CGRect::new(CGPoint::ZERO, CGSize::new(1.0, 1.0));
            let view: Option<Retained<AnyObject>> =
                msg_send![view, initWithFrame: frame, configuration: &*config];
            view.map(Self)
        }
    }

    /// Calls `done` on the main thread once `svg` is drawn.
    pub fn draw(&self, svg: &[u8], done: impl FnOnce(Result<Drawn>) + 'static) {
        let done = Cell::new(Some(done));
        let handler = RcBlock::new(move |out: *mut AnyObject, _: *mut AnyObject| {
            // SAFETY: WebKit passes what the script returned, or null.
            let drawn = unsafe { out.as_ref() }.and_then(read);
            if let Some(done) = done.take() {
                done(drawn.ok_or_else(|| anyhow!("WebKit couldn't draw it")));
            }
        });
        // SAFETY: as in `new`; the block takes the two objects the method documents.
        unsafe {
            let svg: Retained<NSString> =
                msg_send![&*NSData::with_bytes(svg), base64EncodedStringWithOptions: 0usize];
            let args = NSDictionary::from_retained_objects(&[&*NSString::from_str("svg")], &[svg]);
            let world: Retained<AnyObject> = msg_send![
                AnyClass::get(c"WKContentWorld").unwrap_or(class!(NSObject)),
                defaultClientWorld
            ];
            let _: () = msg_send![
                &self.0,
                callAsyncJavaScript: &*NSString::from_str(DRAW),
                arguments: &*args,
                inFrame: std::ptr::null::<AnyObject>(),
                inContentWorld: &*world,
                completionHandler: &*handler
            ];
        }
    }
}

fn read(out: &AnyObject) -> Option<Drawn> {
    let list = out.downcast_ref::<NSArray>()?;
    if list.count() != 4 {
        return None;
    }
    let n = |i| Some(list.objectAtIndex(i).downcast::<NSNumber>().ok()?.as_f32());
    let png = list.objectAtIndex(3).downcast::<NSString>().ok()?;
    // SAFETY: `initWithBase64EncodedString:options:` takes a string and a mask.
    let png: Option<Retained<NSData>> = unsafe {
        let data: Allocated<NSData> = msg_send![class!(NSData), alloc];
        msg_send![data, initWithBase64EncodedString: &*png, options: 0usize]
    };
    Some(Drawn {
        w: n(0)?,
        h: n(1)?,
        scale: n(2)?,
        png: png?.to_vec(),
    })
}
