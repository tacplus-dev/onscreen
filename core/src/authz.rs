// Who reads (#1): only the allowed principals, by their verified email (Config's
// allowed_principals; jody@seabeam.net to start). The platform forwards an IdP's
// `email` claim into the user's token only when the IdP verified it (oauth's
// sign-in), so a token with no email is nobody's and is refused, as is every one
// when the list is empty. Emails compare without case, as mail domains do.

pub fn allowed(email: Option<&str>, principals: &[String]) -> bool {
    let Some(email) = email.map(str::trim).filter(|e| e.contains('@')) else { return false };
    principals.iter().any(|p| p.trim().eq_ignore_ascii_case(email))
}

#[cfg(test)]
mod tests {
    use super::allowed;

    fn list(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_the_allowed_principals_read() {
        let p = list(&["jody@seabeam.net"]);
        assert!(allowed(Some("jody@seabeam.net"), &p));
        assert!(allowed(Some("Jody@SeaBeam.net"), &p));
        assert!(!allowed(Some("someone@seabeam.net"), &p));
        assert!(!allowed(Some("jody@seabeam.net.example"), &p));
    }

    #[test]
    fn no_email_or_no_list_reads_nothing() {
        assert!(!allowed(None, &list(&["jody@seabeam.net"])));
        assert!(!allowed(Some(""), &list(&[""])));
        assert!(!allowed(Some("jody@seabeam.net"), &[]));
    }
}
