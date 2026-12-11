//! Sites where a person is almost always signed in (mail, calendars, banking, health portals,
//! cloud documents, chat). Remember what you read skips them without being told.

/// Hosts matched as themselves or any subdomain.
const SITES: &[&str] = &[
    // Webmail and calendars
    "mail.google.com",
    "calendar.google.com",
    "contacts.google.com",
    "outlook.live.com",
    "outlook.office.com",
    "outlook.office365.com",
    "mail.yahoo.com",
    "mail.proton.me",
    "proton.me",
    "protonmail.com",
    "icloud.com",
    "fastmail.com",
    "mail.zoho.com",
    "hey.com",
    "mail.aol.com",
    "tuta.com",
    "tutanota.com",
    "mail.com",
    // Banking, cards, payments, investing
    "paypal.com",
    "venmo.com",
    "wise.com",
    "revolut.com",
    "chase.com",
    "bankofamerica.com",
    "wellsfargo.com",
    "citi.com",
    "capitalone.com",
    "americanexpress.com",
    "discover.com",
    "usbank.com",
    "hsbc.com",
    "barclays.co.uk",
    "lloydsbank.com",
    "natwest.com",
    "santander.com",
    "monzo.com",
    "starlingbank.com",
    "hdfcbank.com",
    "icicibank.com",
    "onlinesbi.sbi",
    "sbi.co.in",
    "axisbank.com",
    "paytm.com",
    "phonepe.com",
    "coinbase.com",
    "kraken.com",
    "binance.com",
    "schwab.com",
    "fidelity.com",
    "vanguard.com",
    "robinhood.com",
    "etrade.com",
    "stripe.com",
    "square.com",
    "squareup.com",
    "intuit.com",
    "mint.com",
    // Health portals
    "mychart.com",
    "kp.org",
    "zocdoc.com",
    "23andme.com",
    "patient.info",
    "myhealth.va.gov",
    // Cloud documents and drives
    "drive.google.com",
    "docs.google.com",
    "sheets.google.com",
    "slides.google.com",
    "onedrive.live.com",
    "sharepoint.com",
    "dropbox.com",
    "box.com",
    "notion.so",
    "airtable.com",
    // Chat and social inboxes
    "web.whatsapp.com",
    "web.telegram.org",
    "app.slack.com",
    "slack.com",
    "discord.com",
    "teams.microsoft.com",
    "chat.google.com",
    "messenger.com",
    "messages.google.com",
    "signal.org",
];

/// A first label that marks a sign-in area on any domain ("netbanking.example.com").
const LABELS: &[&str] = &[
    "mail",
    "webmail",
    "mychart",
    "patientportal",
    "netbanking",
    "onlinebanking",
    "ebanking",
    "internetbanking",
    "myaccount",
    "accounts",
];

/// Whether `host` is one of the signed-in apps above (case and a trailing dot are ignored).
pub fn is_signed_in_app(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let first = host.split('.').next().unwrap_or("");
    host.contains('.') && LABELS.contains(&first)
        || SITES
            .iter()
            .any(|s| host == *s || host.strip_suffix(s).is_some_and(|p| p.ends_with('.')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_and_their_subdomains_match() {
        for h in [
            "mail.google.com",
            "MAIL.GOOGLE.COM",
            "outlook.office.com",
            "www.paypal.com",
            "secure.chase.com",
            "foo.sharepoint.com",
            "netbanking.examplebank.in",
            "mychart.stjude.org",
            "web.whatsapp.com",
            "app.slack.com",
            "acme.slack.com",
            "drive.google.com.",
            "webmail.university.edu",
        ] {
            assert!(is_signed_in_app(h), "{h}");
        }
    }

    #[test]
    fn other_sites_and_lookalikes_do_not() {
        for h in [
            "google.com",
            "www.google.com",
            "news.ycombinator.com",
            "en.wikipedia.org",
            "notpaypal.com",
            "paypal.com.evil.example",
            "mail",
            "localhost",
            "blog.box.net",
            "example.com",
            "mailchimp.com",
        ] {
            assert!(!is_signed_in_app(h), "{h}");
        }
    }
}
