//! The account behind the player's key (chiacraft plan, phase 1): Profile leads to the Account
//! screen, which shows the 24 words on request, marks them written down and restores from words.
//! A test run keeps its account in `test-account/`, never the player's.

use std::time::Duration;

use weft_sdk::*;

use crate::runner::{R, T};

/// A valid 24-word phrase (BIP-39's all-zero entropy), for restoring.
const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";

fn shown(t: &T, text: &str) -> bool {
    t.c().ui_rect(&format!("text:{text}")).is_some()
}

async fn wait_text(t: &T, text: &str) -> R {
    let what = format!("\"{text}\" on screen");
    t.until(&what, Duration::from_secs(3), |t| shown(t, text))
        .await
}

/// chiacraft (ci-old-1202): the profile's account buttons sit under its fold since style 1 (11-24):
/// a click on them, out of sight, did nothing. Scrolled down to them first.
async fn scroll_to_account(t: &T) -> R {
    t.c().input_cursor(0.5, 0.5);
    t.frames(1).await?;
    t.c().input_scroll(-40.0);
    t.frames(3).await
}

/// chiacraft (ci-rest-1202): the account screen's cards scroll, and since the DID card (phase 4)
/// the words' buttons and Restore sit below the cards' fold: a click there, out of sight, did
/// nothing (CI 12-02: "marked as written down" never came). Scrolls the cards until `query` is
/// inside them, then clicks it.
async fn click_seen(t: &T, query: &str) -> Result<bool, String> {
    let mut scrolled = false;
    for _ in 0..24 {
        let (Some(r), Some(v)) = (t.c().ui_rect(query), t.c().ui_rect("id:account_cards")) else { break };
        let mid = r.y + r.h / 2.0;
        // Whole and clear of the fold, not just its middle: a field across the cards' lower edge
        // took no focus from a click on its middle (CI 12-02: the restore field at 0.83-0.88 of
        // the window, three clicks, 0 chars each time).
        let margin = r.h / 2.0;
        if r.y > v.y + margin && r.y + r.h < v.y + v.h - margin {
            break;
        }
        t.c().input_cursor(v.x + v.w / 2.0, v.y + v.h / 2.0);
        t.frames(1).await?;
        t.c()
            // Against the view's middle: a field across the lower fold has its middle inside, and
            // judged against the bottom it was scrolled further down. Negative brings lower
            // content up (`scroll_to_account`'s -40 reaches the cards below).
            .input_scroll(if mid > v.y + v.h / 2.0 { -5.0 } else { 5.0 });
        t.frames(2).await?;
        scrolled = true;
    }
    // The scroll eases in over frames: a click while it moves lands where the element was (CI
    // 12-02: the restore field missed after a fresh screen's scroll, "0 words").
    if scrolled {
        t.frames(12).await?;
    }
    Ok(t.click_ui(query, 0))
}

/// chiacraft (ci-rest2-1202): clicks the field `query` and types `text` into it, clicking again
/// while the text is not in the focused field (CI 12-02: on the screen opened a second time the
/// first click on the restore field took no focus, the words went nowhere: "0 words").
async fn type_into(t: &T, query: &str, text: &str) -> R {
    for i in 0..3 {
        t.check(click_seen(t, query).await?, &format!("the field {query}"));
        t.frames(2).await?;
        // chiacraft (ci-skipsw-1202): what each try saw (12-02 CI: the restore field stayed empty
        // over all three on the reopened screen).
        let before = t.c().focused_text();
        if before.is_empty() {
            t.c().input_type(text);
            t.frames(2).await?;
        }
        let after = t.c().focused_text();
        t.note(format!(
            "try {}: {query} on screen {}, at {:?}; focused text before {:?} ({} chars), after {} chars",
            i + 1,
            t.c().screen(),
            t.c().ui_rect(query).map(|r| (r.x, r.y, r.w, r.h)),
            before.chars().take(24).collect::<String>(),
            before.chars().count(),
            after.chars().count()
        ));
        if after == text {
            return Ok(());
        }
        t.frames(6).await?;
    }
    t.check_eq(t.c().focused_text(), text.to_string(), &format!("{query} holds the text"));
    Ok(())
}

pub async fn account(t: T) -> R {
    t.screen("core:title").await?;
    t.check(t.c().menu_open(&screens::PROFILE), "cannot open the profile");
    t.screen("core:profile").await?;
    t.frames(2).await?;
    t.shot("profile").await?;
    // The key's label, shortened on 11-24 (839314851: "Your key: worlds know you by it").
    scroll_to_account(&t).await?;
    t.laid_out(&["text:Your key", "text:Copy Key", "text:Account and Words"]);
    let needs_backup = shown(&t, "aren't written down");

    t.click_until_screen("text:Account and Words", "core:account")
        .await?;
    t.frames(2).await?;
    t.shot("account").await?;
    t.laid_out(&[
        "text:Account ",
        "text:Identity ",
        "text:Kept in a file",
        "text:Show My 24 Words",
        "text:Restore from words",
        "id:restore_words",
    ]);
    t.check_eq(shown(&t, "Write your 24 words down"), needs_backup, "the account screen agrees with the profile about the backup");

    // The words appear only on request, in 24 numbered places.
    t.check(!shown(&t, "Anyone with these words"), "the words are hidden until asked for");
    t.check(click_seen(&t, "text:Show My 24 Words").await?, "the Show My 24 Words button");
    wait_text(&t, "Anyone with these words").await?;
    t.frames(2).await?;
    t.shot("words").await?;
    t.laid_out(&["text:1. ", "text:12. ", "text:24. ", "text:Hide Words"]);
    t.check(!shown(&t, "25. "), "exactly 24 words");

    if needs_backup {
        t.check(click_seen(&t, "text:I Wrote Them Down").await?, "the I Wrote Them Down button");
        wait_text(&t, "marked as written down").await?;
        t.check(!shown(&t, "Anyone with these words"), "the words hide again once written down");
        t.check(!shown(&t, "Write your 24 words down"), "no backup reminder once written down");
        t.shot("backed_up").await?;
    } else {
        t.note("this run's account was already written down: the reminder is not checked");
        t.check(click_seen(&t, "text:Hide Words").await?, "the Hide Words button");
        t.until("the words hidden", Duration::from_secs(3), |t| !shown(t, "Anyone with these words"))
            .await?;
    }

    // Words that are not a phrase are refused; a phrase becomes the account from the next start.
    type_into(&t, "id:restore_words", "these are not the words").await?;
    t.check(click_seen(&t, "id:restore").await?, "the Restore button");
    t.frames(6).await?;
    t.shot("restore_refused").await?;
    t.check(!shown(&t, "Restored account"), "nonsense words restore nothing");

    // A fresh screen has an empty field.
    t.c().menu_close();
    t.screen("core:profile").await?;
    scroll_to_account(&t).await?;
    t.click_until_screen("text:Account and Words", "core:account")
        .await?;
    t.frames(2).await?;
    type_into(&t, "id:restore_words", WORDS).await?;
    t.check(click_seen(&t, "id:restore").await?, "the Restore button again");
    wait_text(&t, "Restored account").await?;
    t.shot("restored").await?;

    t.c().menu_close();
    t.screen("core:profile").await?;
    t.c().menu_close();
    t.screen("core:title").await?;
    Ok(())
}
