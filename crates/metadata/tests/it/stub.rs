//! A stand-in for the provider's server on this machine: it answers in the shapes of its documentation, fails on
//! demand, and remembers what it was asked.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    /// Else the body ends where the connection does.
    pub tells_length: bool,
}

impl Reply {
    pub fn json(body: &Value) -> Self {
        Self {
            status: 200,
            headers: vec![("content-type", "application/json;charset=utf-8".to_owned())],
            body: body.to_string().into_bytes(),
            tells_length: true,
        }
    }

    pub fn picture(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            headers: vec![("content-type", "image/jpeg".to_owned())],
            body: body.into(),
            tells_length: true,
        }
    }

    pub fn failure(status: u16) -> Self {
        let body =
            json!({ "success": false, "status_code": 11, "status_message": "Internal error" });
        Self {
            status,
            ..Self::json(&body)
        }
    }

    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

/// A request as it arrived: the path with its query, and the headers in lower case.
#[derive(Debug, Clone)]
pub struct Asked {
    pub path: String,
    pub headers: String,
}

/// Gives the answer to a path; `None` closes the connection without one, as a broken network does.
type Answers = dyn Fn(&str) -> Option<Reply> + Send + Sync;

pub struct Stub {
    pub address: String,
    answers: Arc<Mutex<Box<Answers>>>,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Stub {
    pub async fn new(answers: impl Fn(&str) -> Option<Reply> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stub = Self {
            address: format!("http://{}", listener.local_addr().unwrap()),
            answers: Arc::new(Mutex::new(Box::new(answers))),
            asked: Arc::default(),
        };
        let (answers, asked) = (stub.answers.clone(), stub.asked.clone());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, answers.clone(), asked.clone()));
            }
        });
        stub
    }

    /// Answers differently from now on.
    pub fn now(&self, answers: impl Fn(&str) -> Option<Reply> + Send + Sync + 'static) {
        *self.answers.lock().unwrap() = Box::new(answers);
    }

    /// The requests since the last call.
    pub fn take_asked(&self) -> Vec<Asked> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

async fn serve(
    mut stream: TcpStream,
    answers: Arc<Mutex<Box<Answers>>>,
    asked: Arc<Mutex<Vec<Asked>>>,
) {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) => request.push(byte),
            Err(_) => return,
        }
    }
    let request = String::from_utf8(request).unwrap();
    let (first, headers) = request.split_once("\r\n").unwrap();
    let path = first.split(' ').nth(1).unwrap().to_owned();
    asked.lock().unwrap().push(Asked {
        path: path.clone(),
        headers: headers.to_owned(),
    });
    let reply = answers.lock().unwrap()(&path);
    let Some(reply) = reply else { return };
    let mut head = format!("HTTP/1.1 {} -\r\nconnection: close\r\n", reply.status);
    if reply.tells_length {
        head.push_str(&format!("content-length: {}\r\n", reply.body.len()));
    }
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(&reply.body).await;
}
