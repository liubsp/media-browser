//! The pages over a stand-in for the server, and browsers that visit them.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::future::pending;

use media_browser_program::serve::serve;
use media_browser_web::app::{Web, service};
use media_browser_web::client::Client;
use media_browser_web::relay::Relay;
use reqwest::header::{
    ACCEPT, CONTENT_TYPE, COOKIE, HeaderMap, HeaderValue, LOCATION, ORIGIN, SET_COOKIE, USER_AGENT,
};
use reqwest::redirect::Policy;
use reqwest::{Method, StatusCode};
use tokio::net::TcpListener;
use url::Url;

use crate::stand_in::StandIn;
use crate::stand_in::library::Library;

pub const TV: &str =
    "Mozilla/5.0 (Linux; Android 14; Google TV Streamer) Mobile Chrome/140.0 MediaBrowserApp/0.1.0";
pub const PHONE: &str =
    "Mozilla/5.0 (Linux; Android 16; K) AppleWebKit/537.36 Chrome/140.0 Mobile Safari/537.36";
pub const IPHONE: &str =
    "Mozilla/5.0 (iPhone; CPU iPhone OS 26_0 like Mac OS X) Version/26.0 Mobile Safari/604.1";
pub const MAC: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Version/26.0 Safari/605.1.15";

pub struct Site {
    pub server: StandIn,
    pub address: String,
}

impl Site {
    pub async fn new() -> Self {
        Self::with(Library::new(200)).await
    }

    pub async fn with(library: Library) -> Self {
        Self::over(StandIn::new(library)).await
    }

    pub async fn over(server: StandIn) -> Self {
        let server_url = format!("http://{}", server.start().await);
        Self {
            address: pages_over(&server_url).await,
            server,
        }
    }

    pub fn browser(&self, agent: &'static str) -> Browser {
        Browser::new(&self.address, agent)
    }
}

/// Serves the pages of the server there, and gives their address.
pub async fn pages_over(server_url: &str) -> String {
    pages_with(server_url, None).await
}

/// The same, with the players sent to these pages at `relay_url` for the videos, too.
pub async fn pages_with(server_url: &str, relay_url: Option<&str>) -> String {
    let client = Client::new(&Url::parse(server_url).unwrap()).unwrap();
    let relay = relay_url.map(|url| Relay::at(&Url::parse(url).unwrap()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve(
        listener,
        None,
        service(Web::new(client, relay)),
        pending(),
    ));
    format!("http://{address}")
}

pub struct Page {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

impl Page {
    pub fn header(&self, name: impl reqwest::header::AsHeaderName) -> &str {
        self.headers
            .get(name)
            .map_or("", |value| value.to_str().unwrap())
    }

    /// The page this one leads on to.
    pub fn leads_to(&self) -> &str {
        assert!(
            self.status.is_redirection(),
            "{} {}",
            self.status,
            self.body
        );
        self.header(LOCATION)
    }

    /// The values of an attribute, in the order of the page.
    pub fn all(&self, attribute: &str) -> Vec<String> {
        let start = format!(" {attribute}=\"");
        let parts = self.body.split(&start).skip(1);
        let value = |part: &str| {
            part.split('"')
                .next()
                .unwrap_or_default()
                .replace("&amp;", "&")
        };
        parts.map(value).collect()
    }

    /// The links in the element with this id, up to the next one that has an id.
    pub fn links_in(&self, id: &str) -> Vec<String> {
        let (_, after) = self
            .body
            .split_once(&format!("id=\"{id}\""))
            .unwrap_or_default();
        let part = after.split("</section>").next().unwrap_or_default();
        let links = part.split("href=\"").skip(1);
        links
            .map(|link| link.split('"').next().unwrap_or_default().to_owned())
            .collect()
    }

    pub fn main(&self) -> &str {
        let (_, main) = self.body.split_once("<main").expect("a page has a <main>");
        main.split("</main>").next().unwrap()
    }
}

/// Keeps cookies, and follows no redirects.
pub struct Browser {
    http: reqwest::Client,
    address: String,
    agent: &'static str,
    pub cookies: RefCell<BTreeMap<String, String>>,
}

impl Browser {
    pub fn new(address: &str, agent: &'static str) -> Self {
        let http = reqwest::Client::builder().redirect(Policy::none());
        Self {
            http: http.build().unwrap(),
            address: address.to_owned(),
            agent,
            cookies: RefCell::default(),
        }
    }

    pub async fn open(&self, path: &str) -> Page {
        self.send(Method::GET, path, HeaderMap::new(), String::new())
            .await
    }

    /// Sends a form from our own page.
    pub async fn post(&self, path: &str, form: &str) -> Page {
        let headers = HeaderMap::from_iter([(ORIGIN, self.address.parse().unwrap())]);
        self.send(Method::POST, path, headers, form.to_owned())
            .await
    }

    /// The player's link, as the script on the page asks for it.
    pub async fn play(&self, id: &str) -> String {
        let headers = HeaderMap::from_iter([(ACCEPT, "application/json".parse().unwrap())]);
        let answer = self
            .send(Method::GET, &format!("/play/{id}"), headers, String::new())
            .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
        let answer: serde_json::Value = serde_json::from_str(&answer.body).unwrap();
        answer["link"].as_str().unwrap().to_owned()
    }

    pub async fn send(&self, method: Method, path: &str, headers: HeaderMap, form: String) -> Page {
        let cookies: Vec<_> = self
            .cookies
            .borrow()
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let mut request = self
            .http
            .request(method.clone(), format!("{}{path}", self.address))
            .header(USER_AGENT, self.agent)
            .header(
                COOKIE,
                HeaderValue::from_bytes(cookies.join("; ").as_bytes()).unwrap(),
            )
            .headers(headers);
        if method == Method::POST {
            request = request
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(form);
        }
        let answer = request.send().await.unwrap();
        for cookie in answer.headers().get_all(SET_COOKIE) {
            let cookie = cookie.to_str().unwrap();
            let (name, value) = cookie.split(';').next().unwrap().split_once('=').unwrap();
            if cookie.contains("Max-Age=0") {
                self.cookies.borrow_mut().remove(name);
            } else {
                self.cookies
                    .borrow_mut()
                    .insert(name.to_owned(), value.to_owned());
            }
        }
        Page {
            status: answer.status(),
            headers: answer.headers().clone(),
            body: answer.text().await.unwrap(),
        }
    }

    /// Every page that can be reached by links from Home, by its address.
    pub async fn all_pages(&self) -> BTreeMap<String, Page> {
        let mut pages = BTreeMap::new();
        let mut waiting = BTreeSet::from(["/".to_owned()]);
        while let Some(path) = waiting.pop_first() {
            let page = self.open(&path).await;
            if page.header(CONTENT_TYPE).starts_with("text/html") {
                let links = page.all("href").into_iter().chain(page.all("src"));
                waiting.extend(links.filter(|link| {
                    link.starts_with('/')
                        && !link.starts_with("/play/")
                        && !link.starts_with("/art/")
                        && !pages.contains_key(link)
                        && *link != path
                }));
            }
            pages.insert(path, page);
        }
        pages
    }
}
