//! The download connections (#450): the setting under *Strata → Downloads*
//! reaches the PC service with `POST /downloads`.

use crate::common;

use std::time::Duration;

use common::*;
use serde_json::Value;
use strata_admin_ui::labels::TOO_OLD_FOR_DOWNLOADS;

/// A setup whose idle loop never runs: only the test asks for the status.
async fn quiet() -> Setup {
    setup(true, |c| c.idle_check = Duration::from_secs(3600)).await
}

/// The proxy asks the PC service for its status, as its loops do.
async fn noted(s: &Setup) {
    s.state.ask_pc(&s.state.agent()).await.unwrap();
}

#[tokio::test]
async fn a_changed_setting_reaches_the_pc_service() {
    let s = quiet().await;
    *s.pc.download_connections.lock().unwrap() = Some(16);
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        save_settings(&mut b, &[("DOWNLOAD_CONNECTIONS", "8")])
            .await
            .status(),
        200
    );
    noted(&s).await;
    assert_eq!(*s.pc.downloads_posts.lock().unwrap(), vec![8]);
}

#[tokio::test]
async fn a_matching_setting_sends_nothing() {
    let s = quiet().await;
    *s.pc.download_connections.lock().unwrap() = Some(16);
    noted(&s).await;
    assert!(s.pc.downloads_posts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_older_pc_service_gets_no_downloads_request() {
    let s = quiet().await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    let mut b = logged_in(&s.url).await;
    save_settings(&mut b, &[("DOWNLOAD_CONNECTIONS", "8")]).await;
    noted(&s).await;
    assert!(s.pc.downloads_posts.lock().unwrap().is_empty());
    let page: Value = b.call("strata", &[]).await.json().await.unwrap();
    assert_eq!(page["downloads_unreported"], true, "{page}");
    let html = b.page("/admin/strata/connection").await;
    assert!(
        html.contains(TOO_OLD_FOR_DOWNLOADS),
        "the warning is missing"
    );
}

#[tokio::test]
async fn the_setting_refuses_a_number_outside_1_to_32() {
    let s = quiet().await;
    let mut b = logged_in(&s.url).await;
    for n in ["0", "33"] {
        let resp = save_settings(&mut b, &[("DOWNLOAD_CONNECTIONS", n)]).await;
        assert_eq!(resp.status(), 400, "{n}");
        assert!(
            resp.text()
                .await
                .unwrap()
                .contains("DOWNLOAD_CONNECTIONS: expects a whole number from 1 to 32"),
            "{n}"
        );
    }
    assert_eq!(s.state.cfg().download_connections, 16);
}
