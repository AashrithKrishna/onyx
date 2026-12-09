//! CSV import and export: Chrome, Safari, Firefox, 1Password and Bitwarden column layouts
//! (found by header name, so extra or reordered columns are fine), and the Chrome export format.

use secrecy::{ExposeSecret, SecretString};

use crate::origin::Origin;
use crate::{Error, Result};

/// One row read from a CSV, before it is merged into the vault. No `Debug`: it holds secrets.
pub struct ImportRow {
    /// Normalised origin ("https://example.com").
    pub origin: String,
    pub username: String,
    pub password: SecretString,
    pub notes: String,
    /// An `otpauth://` URI or base32 secret (Safari, 1Password, Bitwarden).
    pub totp: Option<SecretString>,
}

const URL: &[&str] = &["url", "login_uri", "website", "web site", "address"];
const USER: &[&str] = &["username", "login_username", "login"];
const PASS: &[&str] = &["password", "login_password"];
const NOTE: &[&str] = &["note", "notes"];
const TOTP: &[&str] = &["otpauth", "login_totp", "totp", "one-time password"];

fn col(headers: &csv::StringRecord, names: &[&str]) -> Option<usize> {
    headers
        .iter()
        .position(|h| names.contains(&h.trim().to_lowercase().as_str()))
}

fn origin_of(url: &str) -> Option<String> {
    // Bitwarden may hold several URIs, one per line: use the first.
    let u = url.lines().next()?.trim();
    if u.is_empty() {
        return None;
    }
    let u = if u.contains("://") {
        u.to_owned()
    } else {
        format!("https://{u}")
    };
    Origin::parse(&u).ok().map(|o| o.to_string())
}

/// Parses an exported CSV in any supported layout. Rows with no password or an unusable URL
/// (android apps, empty) are skipped. A file with no URL and password columns is `Invalid`.
pub fn import(data: &[u8]) -> Result<Vec<ImportRow>> {
    import_counted(data).map(|(rows, _)| rows)
}

/// [`import`], and how many rows were skipped (no password or an unusable URL).
pub fn import_counted(data: &[u8]) -> Result<(Vec<ImportRow>, usize)> {
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::None)
        .from_reader(data);
    let headers = rdr
        .headers()
        .map_err(|_| Error::Invalid("not a CSV"))?
        .clone();
    let (Some(iu), Some(ip)) = (col(&headers, URL), col(&headers, PASS)) else {
        return Err(Error::Invalid("unrecognised CSV columns"));
    };
    let (iname, inote, itotp) = (
        col(&headers, USER),
        col(&headers, NOTE),
        col(&headers, TOTP),
    );
    let mut out = Vec::new();
    let mut skipped = 0;
    for rec in rdr.records() {
        let rec = rec.map_err(|_| Error::Invalid("bad CSV row"))?;
        let get = |i: Option<usize>| i.and_then(|i| rec.get(i)).unwrap_or("");
        let password = get(Some(ip));
        let Some(origin) = origin_of(get(Some(iu))).filter(|_| !password.is_empty()) else {
            skipped += 1;
            continue;
        };
        let totp = get(itotp).trim();
        out.push(ImportRow {
            origin,
            username: get(iname).to_owned(),
            password: SecretString::from(password.to_owned()),
            notes: get(inote).to_owned(),
            totp: (!totp.is_empty()).then(|| SecretString::from(totp.to_owned())),
        });
    }
    Ok((out, skipped))
}

/// Writes the logins in Chrome's format (`name,url,username,password,note`). The caller has
/// asked for Touch ID and shown the warning; the output holds every password in plain text.
pub fn export(rows: &[ImportRow]) -> Result<Vec<u8>> {
    let mut w = csv::Writer::from_writer(Vec::new());
    w.write_record(["name", "url", "username", "password", "note"])
        .map_err(|_| Error::Storage)?;
    for r in rows {
        let name = r.origin.split("://").nth(1).unwrap_or(&r.origin);
        w.write_record([
            name,
            &r.origin,
            &r.username,
            r.password.expose_secret(),
            &r.notes,
        ])
        .map_err(|_| Error::Storage)?;
    }
    w.into_inner().map_err(|_| Error::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pw(r: &ImportRow) -> &str {
        r.password.expose_secret()
    }

    #[test]
    fn chrome() {
        let csv = "name,url,username,password,note\nex,https://Example.com/login,me,p1,\"two\nlines, ok\"\nbad,android://x,u,p,\nnopw,https://a.test,u,,\n";
        let r = import(csv.as_bytes()).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(
            (r[0].origin.as_str(), r[0].username.as_str(), pw(&r[0])),
            ("https://example.com", "me", "p1")
        );
        assert_eq!(r[0].notes, "two\nlines, ok");
        assert!(r[0].totp.is_none());
    }

    #[test]
    fn safari_with_bom_and_otp() {
        let csv = "\u{feff}Title,URL,Username,Password,Notes,OTPAuth\n\"A \"\"q\"\"\",https://a.test:8443/x,u,\"p,w\",n,otpauth://totp/x?secret=GEZDGNBV\n";
        let r = import(csv.as_bytes()).unwrap();
        assert_eq!(r[0].origin, "https://a.test:8443");
        assert_eq!(pw(&r[0]), "p,w");
        assert_eq!(
            r[0].totp.as_ref().unwrap().expose_secret(),
            "otpauth://totp/x?secret=GEZDGNBV"
        );
    }

    #[test]
    fn firefox_bitwarden_1password() {
        let ff = "url,username,password,httpRealm,formActionOrigin,guid,timeCreated,timeLastUsed,timePasswordChanged\nhttps://f.test,u,p,,https://f.test,{g},1,2,3\n";
        assert_eq!(import(ff.as_bytes()).unwrap()[0].origin, "https://f.test");

        let bw = "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n,0,login,B,note,,0,\"https://b.test\nhttps://b2.test\",bu,bp,JBSWY3DPEHPK3PXP\n";
        let r = import(bw.as_bytes()).unwrap();
        assert_eq!(
            (r[0].origin.as_str(), r[0].username.as_str(), pw(&r[0])),
            ("https://b.test", "bu", "bp")
        );
        assert_eq!(
            r[0].totp.as_ref().unwrap().expose_secret(),
            "JBSWY3DPEHPK3PXP"
        );

        let op = "Title,Url,Username,Password,Notes,Type\nO,o.test,ou,op,on,Login\n";
        let r = import(op.as_bytes()).unwrap();
        assert_eq!(
            (r[0].origin.as_str(), r[0].notes.as_str()),
            ("https://o.test", "on")
        );
    }

    #[test]
    fn rejects_unknown_layout_and_ragged_rows_ok() {
        assert!(import(b"a,b\n1,2\n").is_err());
        assert!(import(b"").is_err());
        let r =
            import(b"url,username,password\nhttps://a.test,u,p,extra\nhttps://b.test,u\n").unwrap();
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn export_round_trips_in_chrome_format() {
        let rows = vec![ImportRow {
            origin: "https://example.com".into(),
            username: "me".into(),
            password: SecretString::from("a\"b,c".to_owned()),
            notes: "x\ny".into(),
            totp: None,
        }];
        let out = export(&rows).unwrap();
        assert!(out.starts_with(b"name,url,username,password,note\n"));
        let back = import(&out).unwrap();
        assert_eq!(
            (
                back[0].origin.as_str(),
                pw(&back[0]),
                back[0].notes.as_str()
            ),
            ("https://example.com", "a\"b,c", "x\ny")
        );
    }
}
