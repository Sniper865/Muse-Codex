//! Email wake-up: when the user sends an order in the chat, email
//! their Muse so it checks the order inbox right away instead of
//! waiting for its next scheduled look. Muse has no inbound
//! webhook; an email from an address the user verified with Muse
//! counts as their own request and wakes it.
//!
//! Sending runs on a background thread with lettre over TLS only:
//! STARTTLS on 587 or implicit TLS on 465. The app password is read
//! from the local config and only ever sent to the SMTP server the
//! user configured. The order text itself is not emailed, only the
//! chat title, so nothing private leaves the PC.

use lettre::message::{header::ContentType, Mailbox};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};
use musecodex::EmailNotify;
use std::time::Duration;

pub const SUBJECT: &str = "Muse Codex: nueva orden";

fn build_message(settings: &EmailNotify, chat_title: &str, test: bool) -> Result<Message, String> {
    let from: Mailbox = settings
        .from_email
        .trim()
        .parse()
        .map_err(|_| "El correo remitente no es válido.".to_string())?;
    let to: Mailbox = settings
        .muse_email
        .trim()
        .parse()
        .map_err(|_| "El correo de tu Muse no es válido.".to_string())?;
    let title = chat_title.trim().replace(['\r', '\n'], " ");
    let body = if test {
        "Correo de prueba de Muse Codex.\n\n\
         Si tu Muse recibe esto, el aviso por correo funciona: al \
         enviar una orden en el chat de Muse Codex recibirá un \
         correo como este y revisará la bandeja de órdenes al momento.\n"
            .to_string()
    } else {
        format!(
            "Hay una orden nueva en Muse Codex (chat «{title}»).\n\n\
             Revisa la bandeja de órdenes de Muse Codex ahora, \
             ejecútala según mis permisos y responde dentro del chat \
             de la app.\n"
        )
    };
    Message::builder()
        .from(from)
        .to(to)
        .subject(if test {
            "Muse Codex: correo de prueba"
        } else {
            SUBJECT
        })
        .header(ContentType::TEXT_PLAIN)
        .body(body)
        .map_err(|e| format!("No se pudo preparar el correo: {e}"))
}

/// Send one wake-up email, blocking. Call from a background thread.
pub fn send_wake_email(settings: &EmailNotify, chat_title: &str, test: bool) -> Result<(), String> {
    settings.validate().map_err(|e| format!("{e:#}"))?;
    let email = build_message(settings, chat_title, test)?;
    let creds = Credentials::new(
        settings.smtp_username.trim().to_string(),
        settings.smtp_password.clone(),
    );
    let host = settings.smtp_host.trim();
    // TLS is required in both modes; there is no plaintext path, so
    // the app password never travels in the clear.
    let builder = if settings.smtp_port == 465 {
        SmtpTransport::relay(host)
    } else {
        SmtpTransport::starttls_relay(host)
    }
    .map_err(|e| format!("Servidor SMTP no válido: {e}"))?;
    let mailer = builder
        .port(settings.smtp_port)
        .credentials(creds)
        .timeout(Some(Duration::from_secs(30)))
        .build();
    mailer
        .send(&email)
        .map(|_| ())
        .map_err(|e| format!("No se pudo enviar el correo de aviso: {e}"))
}

/// Fire-and-forget wake-up on a background thread. The result is
/// reported through the channel so the GUI can surface failures
/// without blocking sending the order itself.
pub fn spawn_wake_email(
    settings: EmailNotify,
    chat_title: String,
    test: bool,
) -> std::sync::mpsc::Receiver<Result<(), String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(send_wake_email(&settings, &chat_title, test));
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> EmailNotify {
        EmailNotify {
            enabled: true,
            muse_email: "name@muse.ai".into(),
            smtp_host: "smtp.gmail.com".into(),
            smtp_port: 587,
            smtp_username: "user@example.com".into(),
            smtp_password: "app-password".into(),
            from_email: "user@example.com".into(),
        }
    }

    #[test]
    fn message_has_subject_and_no_order_text() {
        let msg = build_message(&settings(), "Prueba\ncon salto", false).unwrap();
        let raw = String::from_utf8_lossy(&msg.formatted()).into_owned();
        assert!(raw.contains(SUBJECT), "subject present: {raw}");
        // Body is quoted-printable encoded; check the ASCII parts.
        assert!(raw.contains("Muse Codex"), "mentions the app");
        assert!(
            raw.contains("Prueba con salto"),
            "title newline became space"
        );
        assert!(!raw.contains('\r') || raw.contains("\r\n"));
    }

    #[test]
    fn invalid_settings_fail_before_connecting() {
        let mut bad = settings();
        bad.smtp_port = 25;
        assert!(send_wake_email(&bad, "chat", false).is_err());
        let mut bad = settings();
        bad.muse_email = "nope".into();
        assert!(send_wake_email(&bad, "chat", false).is_err());
    }
}
