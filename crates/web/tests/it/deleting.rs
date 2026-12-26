use std::time::Duration;

use media_browser_api::API_VERSION;
use reqwest::StatusCode;
use reqwest::header::{CACHE_CONTROL, SET_COOKIE};
use serde_json::json;
use tokio::time::timeout;

use crate::site::{Browser, Page, Site, TV};
use crate::stand_in::StandIn;

fn order(server: &StandIn, order: serde_json::Value) {
    server.order(serde_json::from_value(order).unwrap());
}

/// Opens the question and answers it with Delete.
async fn delete(browser: &Browser, question: &str) -> Page {
    let page = browser.open(question).await;
    assert_eq!(page.status, StatusCode::OK, "{question}");
    let token = &page.all("value")[0];
    browser.post(question, &format!("shown={token}")).await
}

#[tokio::test]
async fn the_question_names_what_goes_and_waits_switched_off() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    for (path, title, amount, keep, out) in [
        (
            "/delete?item=0",
            "Delete the film Harbour Lights?",
            "1 video · 1 subtitle · 2 pictures, texts and extras · 33.5 GiB",
            "/film/0",
            "/films",
        ),
        (
            "/delete?item=e25",
            "Delete episode 5 of season 2 of Harbour Lights?",
            "A Visitor from the Mainland · 1 video · 1 subtitle · 2 pictures, texts and extras · 21.0 GiB",
            "/episode/e25",
            "/series/s1",
        ),
        (
            "/delete?item=e26",
            "Delete episode 6 of season 2 of Harbour Lights?",
            "1 video · 1 subtitle · 2 pictures, texts and extras · 21.4 GiB",
            "/episode/e26",
            "/series/s1",
        ),
        (
            "/delete?item=v7",
            "Delete the video Paper.Moons.2024",
            "1 video · 1 subtitle · 2 pictures, texts and extras · 7.0 GiB",
            "/video/v7",
            "/folders",
        ),
        (
            "/delete?series=s1&season=2",
            "Delete Season 2 of Harbour Lights?",
            "8 videos · 1 subtitle · 5 pictures, texts and extras · 166 GiB",
            "/series/s1/delete",
            "/series/s1",
        ),
        (
            "/delete?series=s1",
            "Delete all of Harbour Lights?",
            "24 videos · 1 subtitle · 2 pictures, texts and extras · 497 GiB",
            "/series/s1/delete",
            "/series",
        ),
    ] {
        let page = tv.open(path).await;
        assert_eq!(page.header(CACHE_CONTROL), "no-store");
        let main = page.main();
        assert!(
            main.contains(title) && main.contains(amount),
            "{path}: {main}"
        );
        assert!(main.contains("It can't be undone."));
        let only_all = path == "/delete?series=s1";
        assert_eq!(main.contains("Some other files stay."), only_all);
        assert!(main.contains("notes.txt"));
        assert_eq!(main.contains("and 2 more"), path.contains("season=2"));
        assert_eq!(
            page.all("href")
                .into_iter()
                .filter(|link| link.starts_with('/')
                    && !link.contains('.')
                    && !link.contains("?v="))
                .collect::<Vec<_>>(),
            [keep, out],
            "{path}"
        );
        // As style.css describes it: it does nothing until the script switches it on.
        assert!(main.contains("<button type=\"button\" aria-disabled=\"true\" class=\"button button--danger\" data-icon=\"delete\" data-danger"));
        assert!(main.contains("data-start=\"always\""));
    }
    assert_eq!(site.server.seen().deleted.len(), 0);
}

/// What the library knows may be older than the question.
#[tokio::test]
async fn the_question_counts_what_is_there_and_not_what_the_series_page_shows() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    order(&site.server, json!({ "taken": true }));
    let page = tv.open("/delete?series=s1&season=2").await;
    let main = page.main();
    assert!(main.contains("7 videos") && !main.contains("8 "), "{main}");
}

#[tokio::test]
async fn afterwards_it_goes_on_to_a_page_that_stays() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    for (question, after) in [
        ("/delete?item=0", "/films"),
        ("/delete?item=v7", "/folders"),
        ("/delete?item=e25", "/series/s1"),
        ("/delete?series=s1&season=1", "/series/s1"),
        ("/delete?series=s1&season=2", "/series/s1"),
        ("/delete?series=s1&season=3", "/series"),
        ("/delete?series=s300", "/series"),
    ] {
        let kept = tv.open(question).await.all("href");
        assert_eq!(delete(&tv, question).await.leads_to(), after, "{question}");
        assert_eq!(
            tv.open(question).await.status,
            StatusCode::NOT_FOUND,
            "{question} is asked again"
        );
        let about = kept.iter().find(|link| {
            ["/film/", "/episode/", "/video/"]
                .iter()
                .any(|kind| link.starts_with(kind))
        });
        if let Some(about) = about {
            let page = tv.open(about).await;
            assert_eq!(page.status, StatusCode::NOT_FOUND);
            assert!(
                page.body.contains("data-gone"),
                "going back would stop at {about}"
            );
        }
    }
    assert_eq!(site.server.seen().deleted.len(), 7);
}

#[tokio::test]
async fn nothing_goes_when_the_form_or_the_files_do_not_fit() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let question = "/delete?series=s1&season=2";
    for form in ["", "shown=", "other=1"] {
        assert_eq!(
            tv.post(question, form).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    let page = tv.open(question).await;
    assert!(!page.body.contains("Nothing was deleted"));
    order(&site.server, json!({ "changed": true }));
    let answer = tv
        .post(question, &format!("shown={}", page.all("value")[0]))
        .await;
    assert_eq!(answer.leads_to(), question);
    let again = tv.open(question).await;
    assert!(
        again
            .main()
            .contains("Nothing was deleted: the files changed meanwhile")
    );
    assert_ne!(again.all("value")[0], page.all("value")[0]);
    assert!(
        !tv.open(question).await.body.contains("Nothing was deleted"),
        "said once is enough"
    );
    assert_eq!(
        (site.server.seen().deleted.len(), site.server.seen().refused),
        (0, 1)
    );
}

#[tokio::test]
async fn what_the_disk_refused_is_named() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let question = "/delete?series=s1&season=2";
    order(&site.server, json!({ "refuses": true }));
    let left = delete(&tv, question).await.leads_to().to_owned();
    let page = tv.open(&left).await;
    assert!(
        page.main().contains("4 files are still there")
            && page.main().contains("The other 4 were deleted.")
    );
    assert_eq!(page.main().matches("<li").count(), 4);
    assert!(
        page.main().contains("Harbour.Lights.S02E08.mkv")
            && page.all("href").contains(&question.to_owned())
    );
    order(&site.server, json!({ "refuses": false }));
    assert_eq!(delete(&tv, question).await.leads_to(), "/series/s1");
    assert_eq!(
        tv.open(&left).await.status,
        StatusCode::NOT_FOUND,
        "nothing is left any more"
    );
}

const UNSURE: &str = "didn't say whether anything was deleted";

/// Whatever a proxy says in the server's place, nobody knows what came of the deletion until the server is back.
#[tokio::test]
async fn while_the_server_is_away_the_answer_leads_back_to_the_question() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let question = "/delete?item=e25";
    for status in [404, 403, 409, 502, 200] {
        let token = tv.open(question).await.all("value")[0].clone();
        order(&site.server, json!({ "away": true, "proxy": status }));
        let answer = tv.post(question, &format!("shown={token}")).await;
        assert_eq!(answer.leads_to(), question, "{status}");
        for _ in 0..2 {
            let page = tv.open(question).await;
            assert_eq!(page.status, StatusCode::SERVICE_UNAVAILABLE, "{status}");
            assert!(page.main().contains("data-retry"), "{status}");
            // However long that lasts, the browser still knows it afterwards.
            assert!(page.header(SET_COOKIE).contains("unsure"), "{status}");
        }
        order(&site.server, json!({ "away": false }));
        assert!(tv.open(question).await.main().contains(UNSURE), "{status}");
        assert!(!tv.open(question).await.main().contains(UNSURE), "{status}");
    }
}

#[tokio::test]
async fn a_deletion_whose_answer_was_lost_is_seen_once_the_server_is_back() {
    for status in [404, 403, 409, 502, 200] {
        let site = Site::new().await;
        let tv = site.browser(TV);
        let question = "/delete?item=0";
        let token = tv.open(question).await.all("value")[0].clone();
        order(
            &site.server,
            json!({ "lost_deletion": true, "proxy": status }),
        );
        let answer = tv.post(question, &format!("shown={token}")).await;
        assert_eq!(answer.leads_to(), question, "{status}");
        assert_eq!(site.server.seen().deleted.len(), 1);
        let page = tv.open(question).await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{status}");
        assert!(page.main().contains("It isn't there any more"), "{status}");
    }
}

/// Such a server may have done it all the same.
#[tokio::test]
async fn a_deletion_by_a_server_that_does_not_fit_leaves_it_open_too() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let question = "/delete?item=0";
    let right = json!({ "version": API_VERSION, "garbled": false });
    for (wrong, words) in [
        (json!({ "version": "another" }), "Update both"),
        (json!({ "garbled": true }), "can't be understood"),
    ] {
        let token = tv.open(question).await.all("value")[0].clone();
        order(&site.server, wrong);
        let answer = tv.post(question, &format!("shown={token}")).await;
        assert_eq!(answer.leads_to(), question);
        assert!(tv.open(question).await.main().contains(words));
        order(&site.server, right.clone());
        assert!(tv.open(question).await.main().contains(UNSURE));
    }
}

#[tokio::test]
async fn a_deletion_that_failed_brings_the_question_back_and_says_so() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    order(&site.server, json!({ "breaks": true }));
    assert_eq!(
        delete(&tv, "/delete?item=0").await.leads_to(),
        "/delete?item=0"
    );
    let again = tv.open("/delete?item=0").await;
    assert!(again.main().contains(UNSURE), "{}", again.main());
    assert!(!again.main().contains("Nothing was deleted"));
    assert!(!tv.open("/delete?item=0").await.main().contains(UNSURE));

    // If it is gone after all, the next question knows nothing of it.
    delete(&tv, "/delete?item=0").await;
    site.server.library(|library| library.take("0"));
    assert_eq!(
        tv.open("/delete?item=0").await.status,
        StatusCode::NOT_FOUND
    );
    assert!(!tv.open("/delete?item=1").await.main().contains(UNSURE));
}

#[tokio::test]
async fn a_server_that_knows_no_folder_holds_up_no_deletion() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let token = tv.open("/delete?item=v7").await.all("value")[0].clone();
    order(&site.server, json!({ "folderless": true }));
    let form = format!("shown={token}");
    let answer = tv.post("/delete?item=v7", &form);
    let answer = timeout(Duration::from_secs(5), answer).await;
    assert_eq!(answer.expect("an answer").leads_to(), "/folders");
}

#[tokio::test]
async fn nothing_offers_to_delete_what_can_not_be_deleted() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    site.server.library(|library| {
        library.film("0").file.deletable = false;
        library.series[0].deletable = false;
        for season in &mut library.series[0].seasons {
            season
                .episodes
                .iter_mut()
                .for_each(|episode| episode.file.deletable = false);
        }
    });
    // Film 7 is on a disk that is away.
    for path in ["/film/0", "/film/7", "/series/s1", "/episode/e25"] {
        assert!(!tv.open(path).await.body.contains("delete"), "{path}");
    }
    for path in [
        "/series/s1/delete",
        "/delete?series=s1",
        "/delete?item=0",
        "/delete?item=7",
    ] {
        let page = tv.open(path).await;
        assert_eq!(page.status, StatusCode::FORBIDDEN, "{path}");
        assert!(page.main().contains("can't be deleted now"));
    }
    assert!(
        tv.open("/film/1")
            .await
            .body
            .contains("href=\"/delete?item=1\"")
    );
}
