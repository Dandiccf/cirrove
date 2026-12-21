//! A local browser page with fixed copy. The authorization result stays in Cirrove.

pub(super) enum Page {
    Continue,
    SelectDrive,
    Incomplete,
    Invalid,
}

impl Page {
    pub(super) fn response(&self, request: &str) -> String {
        let german = request
            .lines()
            .skip(1)
            .take_while(|line| !line.is_empty())
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("Accept-Language"))
            .and_then(|(_, value)| value.trim().split(['-', ';', ',']).next())
            .is_some_and(|language| language.eq_ignore_ascii_case("de"));
        let (lang, heading, instruction, close) = match (self, german) {
            (Self::Continue, false) => (
                "en",
                "Sign-in received",
                "Return to Cirrove to continue setting up your drive.",
                "You can close this tab.",
            ),
            (Self::SelectDrive, false) => (
                "en",
                "Sign-in received",
                "Return to Cirrove to continue. If prompted, select your drive there.",
                "You can close this tab.",
            ),
            (Self::Incomplete, false) => (
                "en",
                "Sign-in incomplete",
                "Return to Cirrove to try connecting again.",
                "You can close this tab.",
            ),
            (Self::Invalid, false) => (
                "en",
                "Invalid sign-in request",
                "Start sign-in again from the Cirrove window.",
                "You can close this tab.",
            ),
            (Self::Continue, true) => (
                "de",
                "Anmeldung empfangen",
                "Kehren Sie zu Cirrove zurück, um Ihr Laufwerk einzurichten.",
                "Sie können diesen Tab schließen.",
            ),
            (Self::SelectDrive, true) => (
                "de",
                "Anmeldung empfangen",
                "Kehren Sie zu Cirrove zurück. Wählen Sie Ihr Laufwerk aus, falls Cirrove Sie danach fragt.",
                "Sie können diesen Tab schließen.",
            ),
            (Self::Incomplete, true) => (
                "de",
                "Anmeldung nicht abgeschlossen",
                "Kehren Sie zu Cirrove zurück und versuchen Sie es erneut.",
                "Sie können diesen Tab schließen.",
            ),
            (Self::Invalid, true) => (
                "de",
                "Ungültige Anmeldeanfrage",
                "Starten Sie die Anmeldung erneut im Cirrove-Fenster.",
                "Sie können diesen Tab schließen.",
            ),
        };
        let received = matches!(self, Self::Continue | Self::SelectDrive);
        let (symbol, tone) = if received {
            ("✓", "received")
        } else {
            ("!", "attention")
        };
        let style = include_str!("callback_page.css");
        let body = format!(
            "<!doctype html>\n\
             <html lang=\"{lang}\">\n\
             <meta charset=\"utf-8\">\n\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
             <title>{heading} · Cirrove</title>\n\
             <style>{style}</style>\n\
             <main>\n\
             <p class=\"brand\">Cirrove</p>\n\
             <span class=\"status {tone}\" aria-hidden=\"true\">{symbol}</span>\n\
             <h1>{heading}</h1>\n\
             <p>{instruction}</p>\n\
             <p class=\"hint\">{close}</p>\n\
             </main>\n\
             </html>\n"
        );
        let status = if matches!(self, Self::Invalid) {
            "400 Bad Request"
        } else {
            "200 OK"
        };
        format!(
            "HTTP/1.1 {status}\r\n\
             Content-Type: text/html; charset=utf-8\r\n\
             Cache-Control: no-store\r\n\
             Referrer-Policy: no-referrer\r\n\
             Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n\
             X-Content-Type-Options: nosniff\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_page_uses_only_fixed_copy_and_reports_its_byte_length() {
        let request = "GET /?code=example-code&state=example-state HTTP/1.1\r\nAccept-Language: de-DE,en;q=0.8\r\n\r\n";
        let rendered = Page::SelectDrive.response(request);
        let (headers, page) = rendered.split_once("\r\n\r\n").expect("HTTP response");
        assert!(headers.contains("Content-Type: text/html; charset=utf-8"));
        assert!(headers.contains("Cache-Control: no-store"));
        assert!(headers.contains("Referrer-Policy: no-referrer"));
        assert!(headers.contains(&format!("Content-Length: {}\r\n", page.len())));
        assert!(page.contains("<html lang=\"de\">"));
        assert!(page.contains("Wählen Sie Ihr Laufwerk aus, falls Cirrove Sie danach fragt."));
        assert!(!page.contains("example-code"));
        assert!(!page.contains("example-state"));
    }

    #[test]
    fn callback_page_gives_the_right_next_step() {
        assert!(
            Page::Continue
                .response("")
                .contains("continue setting up your drive")
        );
        let incomplete = Page::Incomplete.response("");
        assert!(incomplete.contains("<h1>Sign-in incomplete</h1>"));
        assert!(!incomplete.contains("<h1>Sign-in received</h1>"));
        assert!(
            Page::Invalid
                .response("")
                .starts_with("HTTP/1.1 400 Bad Request")
        );
    }
}
