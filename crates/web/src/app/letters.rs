//! The letters beside a long grid, which lead to the first title that begins with each.

use topcoat::Result;
use topcoat::context::Cx;
use topcoat::view::{View, component, view};

use super::parts::Card;

/// A grid with fewer titles is quicker to walk through.
const LEAST_TITLES: usize = 40;

/// As many as stand below each other on a TV and can still be read.
const MOST_LETTERS: usize = 20;

pub struct Jump {
    sign: String,
    anchor: String,
}

/// Finds where the letters lead, and marks the cards there. The cards are in the order of their titles; letters with few
/// titles are left out where there are too many, and are then reached through the letter before.
pub fn mark_letters(cards: &mut [Card]) -> Vec<Jump> {
    if cards.len() < LEAST_TITLES {
        return Vec::new();
    }
    let mut starts: Vec<(String, usize)> = Vec::new();
    for (at, card) in cards.iter().enumerate() {
        let sign = first_sign(&card.title);
        if starts.iter().all(|(known, _)| *known != sign) {
            starts.push((sign, at));
        }
    }
    while starts.len() > MOST_LETTERS {
        // The one that leads the fewest titles past the letter before it.
        let past = |i: &usize| starts[*i].1 - starts[*i - 1].1;
        let Some(least) = (1..starts.len()).min_by_key(past) else {
            break;
        };
        starts.remove(least);
    }
    let jumps = starts.into_iter().map(|(sign, at)| {
        let code: Vec<String> = sign
            .chars()
            .map(|c| format!("{:x}", u32::from(c)))
            .collect();
        let anchor = format!("at-{}", code.join("-"));
        cards[at].anchor = Some(anchor.clone());
        Jump { sign, anchor }
    });
    jumps.collect()
}

/// The first letter as a capital, or `#` where a title begins with a digit or another sign, as the server sorts it.
fn first_sign(title: &str) -> String {
    match title.chars().next() {
        Some(sign) if sign.is_alphabetic() => sign.to_uppercase().collect(),
        _ => "#".to_owned(),
    }
}

#[component]
pub async fn letters(cx: &Cx, jumps: Vec<Jump>) -> Result<impl View> {
    Ok(view! {
        if !jumps.is_empty() {
            <nav class="letters" data-grid="" id="letters" aria-label="Jump to a letter">
                for jump in jumps {
                    <a href=(format!("#{}", jump.anchor))>(jump.sign)</a>
                }
            </nav>
        }
    })
}
