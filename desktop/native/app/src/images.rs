//! Slide images from the connected server through GPUI's own image loading: `img("http://…/api/docs/…/view/3.webp")`
//! asks the app's HTTP client, which is this one. It fetches only URLs of the server the app is connected to — with
//! the app's credentials (es_api::Client) — and refuses every other URL, so no image of a page or a message can make
//! the app send its login anywhere else. A few threads do the blocking requests.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};

use futures::channel::oneshot;
use futures::future::BoxFuture;
use gpui_kit::http_client::{self, AsyncBody, HttpClient, Response, Url};

/// Requests at once: thumbnails come by the dozen, slides a few at a time.
const WORKERS: usize = 6;

type Job = Box<dyn FnOnce() + Send>;

pub struct ServerImages {
    client: RwLock<Option<Arc<es_api::Client>>>,
    jobs: Mutex<mpsc::Sender<Job>>,
    /// Images fetched (the smoke run checks the window loaded some).
    served: Arc<AtomicUsize>,
}

impl ServerImages {
    pub fn new() -> Arc<ServerImages> {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..WORKERS {
            let rx = rx.clone();
            std::thread::Builder::new()
                .name(format!("images-{i}"))
                .spawn(move || {
                    loop {
                        let job = match rx.lock() {
                            Ok(rx) => rx.recv(),
                            Err(_) => return,
                        };
                        match job {
                            Ok(job) => job(),
                            Err(_) => return,
                        }
                    }
                })
                .expect("image thread");
        }
        Arc::new(ServerImages { client: RwLock::new(None), jobs: Mutex::new(tx), served: Arc::default() })
    }

    /// The server images come from (None: not connected — every image fails).
    pub fn set_client(&self, client: Option<Arc<es_api::Client>>) {
        *self.client.write().unwrap() = client;
    }

    pub fn served(&self) -> usize {
        self.served.load(Ordering::Relaxed)
    }
}

impl HttpClient for ServerImages {
    fn user_agent(&self) -> Option<&http_client::http::HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(&self, request: http_client::Request<AsyncBody>) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let uri = request.uri().to_string();
        let client = self.client.read().unwrap().clone();
        let (tx, rx) = oneshot::channel();
        let served = self.served.clone();
        let ok = match client {
            Some(client) if request.method() == http_client::Method::GET => match client.path_of(&uri) {
                Some(path) => self
                    .jobs
                    .lock()
                    .unwrap()
                    .send(Box::new(move || {
                        let answer = client.get_bytes(&path);
                        if answer.is_ok() {
                            served.fetch_add(1, Ordering::Relaxed);
                        }
                        let _ = tx.send(answer);
                    }))
                    .is_ok(),
                None => false,
            },
            _ => false,
        };
        Box::pin(async move {
            anyhow::ensure!(ok, "not an image of the connected server: {uri}");
            let answer = rx.await.map_err(|_| anyhow::anyhow!("the request for {uri} was dropped"))?;
            let (status, bytes) = match answer {
                Ok(bytes) => (200, bytes),
                Err(es_api::ApiError::Status { status, message }) => (status, message.into_bytes()),
                Err(e) => anyhow::bail!("{uri}: {e}"),
            };
            Ok(Response::builder().status(status).body(AsyncBody::from(bytes))?)
        })
    }
}
