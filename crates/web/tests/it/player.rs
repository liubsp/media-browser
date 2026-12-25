use media_browser_api::File;
use media_browser_web::device::Device;
use media_browser_web::player::{Player, link};

use crate::stand_in::library::film;

const URL: &str = "https://media.example/media/0a1b/Dune%3B%20Part%20Two%20(2024).mkv";
const MKV: &str = "video/x-matroska";

fn file(url: &str, mime: &str) -> File {
    let mut file = film(3).file;
    (file.url, file.mime) = (url.to_owned(), mime.to_owned());
    file
}

#[test]
fn each_device_opens_its_player_with_the_link_as_it_is() {
    let made = |device, player| link(device, player, &file(URL, MKV), "Dune: Part Two");
    assert_eq!(
        made(Device::Android, Player::JustPlayer),
        "intent://media.example/media/0a1b/Dune%3B%20Part%20Two%20(2024).mkv#Intent;scheme=https;\
         action=android.intent.action.VIEW;type=video/x-matroska;package=com.brouken.player;S.title=Dune%3A%20Part%20Two;end"
    );
    assert_eq!(
        made(Device::Android, Player::Vlc),
        "intent://media.example/media/0a1b/Dune%3B%20Part%20Two%20(2024).mkv#Intent;scheme=https;\
         action=android.intent.action.VIEW;type=video/x-matroska;package=org.videolan.vlc;S.title=Dune%3A%20Part%20Two;end"
    );
    assert_eq!(
        made(Device::Ios, Player::Vlc),
        "vlc-x-callback://x-callback-url/stream?url=https%3A%2F%2Fmedia.example%2Fmedia%2F0a1b%2FDune%253B%2520Part%2520Two%2520%282024%29.mkv"
    );
    for device in [Device::Mac, Device::Windows, Device::Linux] {
        assert_eq!(made(device, Player::Vlc), "/play/3.xspf");
    }
}

#[test]
fn a_video_served_over_http_is_opened_over_http() {
    let url = "http://192.168.1.5:8096/media/0a1b/Alien.mp4";
    assert_eq!(
        link(
            Device::Android,
            Player::JustPlayer,
            &file(url, "video/mp4"),
            "Alien"
        ),
        "intent://192.168.1.5:8096/media/0a1b/Alien.mp4#Intent;scheme=http;action=android.intent.action.VIEW;\
         type=video/mp4;package=com.brouken.player;S.title=Alien;end"
    );
}

#[test]
fn no_title_breaks_out_of_its_place() {
    let titled = |title| {
        link(
            Device::Android,
            Player::JustPlayer,
            &file("https://m.example/a.mkv", MKV),
            title,
        )
    };
    let around = |title: &str| {
        format!(
            "intent://m.example/a.mkv#Intent;scheme=https;action=android.intent.action.VIEW;type=video/x-matroska;\
             package=com.brouken.player;S.title={title};end"
        )
    };
    assert_eq!(
        titled("Pros; & #Cons;end"),
        around("Pros%3B%20%26%20%23Cons%3Bend")
    );
    assert_eq!(
        titled("100% 雪's \"x\""),
        around("100%25%20%E9%9B%AA%27s%20%22x%22")
    );
}
