"""Send one plain-text SMTP message from a bounded JSON request on stdin.

Exit codes are consumed by mail.rs. SMTP replies and message data stay private.
"""

from email.headerregistry import Address
from email.message import EmailMessage
from email.policy import SMTP
from ipaddress import ip_address
import json
import re
import smtplib
import ssl
import sys
from unicodedata import category


INVALID_REQUEST = 10
CONNECT_FAILED = 11
TLS_FAILED = 12
AUTH_FAILED = 13
SENDER_REJECTED = 14
RECIPIENT_REJECTED = 15
MESSAGE_REJECTED = 16
TIMEOUT = 17
DELIVERY_UNKNOWN = 18
HELPER_FAILED = 19

DOMAIN_LABEL = re.compile(r"[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?")
LOCAL_ATOM = re.compile(r"[A-Za-z0-9!#$%&'*+/=?^_\x60{|}~-]+")


def valid_domain(domain):
    return len(domain) <= 253 and all(
        DOMAIN_LABEL.fullmatch(label) for label in domain.split(".")
    )


def mailbox(value):
    local, sep, domain = value.partition("@")
    if not (
        sep and len(value) <= 254 and len(local) <= 64 and valid_domain(domain)
        and all(LOCAL_ATOM.fullmatch(atom) for atom in local.split("."))
    ):
        raise ValueError()
    return Address(username=local, domain=domain)


def header(value, allow_empty=False):
    if (
        len(value.encode("utf-8")) > 160
        or (not allow_empty and not value.strip())
        or any(category(char) in {"Cc", "Zl", "Zp"} for char in value)
    ):
        raise ValueError()
    return value


def prepare(request):
    config = request["config"]
    host = config["host"]
    port = config["port"]
    mode = config["security"]
    if type(port) is not int or not 0 < port <= 65535:
        raise ValueError()
    try:
        host_ip = ip_address(host)
    except ValueError:
        host_ip = None
        if not valid_domain(host):
            raise ValueError()

    user = config["username"]
    password = config["password"]
    if mode == "plain":
        if host_ip is None or not host_ip.is_loopback or user is not None or password is not None:
            raise ValueError()
    elif mode not in {"ssl", "starttls"}:
        raise ValueError()
    if user is not None or password is not None:
        if not all(
            isinstance(field, str) and 0 < len(field) <= 1024
            and all(" " <= char <= "~" for char in field)
            for field in (user, password)
        ):
            raise ValueError()

    sender = mailbox(config["from"])
    recipient = mailbox(request["to"])
    text = request["text"]
    if (
        len(text.encode("utf-8")) > 4000 or not text.strip()
        or any(category(char) == "Cc" and char not in "\r\n\t" for char in text)
    ):
        raise ValueError()
    message = EmailMessage(policy=SMTP)
    message["From"] = Address(
        display_name=header(config["from_name"], allow_empty=True),
        username=sender.username,
        domain=sender.domain,
    )
    message["To"] = recipient
    message["Subject"] = header(request["subject"])
    message.set_content(text, cte="base64")
    return sender.addr_spec, recipient.addr_spec, message.as_bytes()


def deliver(config, sender, recipient, message):
    mode = config["security"]
    context = ssl.create_default_context() if mode != "plain" else None
    host, port = config["host"], config["port"]
    try:
        client = (
            smtplib.SMTP_SSL(host, port, timeout=5, context=context)
            if mode == "ssl" else smtplib.SMTP(host, port, timeout=5)
        )
    except TimeoutError:
        return TIMEOUT
    except ssl.SSLError:
        return TLS_FAILED
    except OSError:
        return CONNECT_FAILED

    try:
        if mode == "starttls":
            try:
                client.starttls(context=context)
            except (OSError, ValueError):
                return TLS_FAILED
        try:
            client.ehlo_or_helo_if_needed()
        except OSError:
            return CONNECT_FAILED

        if config["username"] is not None:
            try:
                client.login(config["username"], config["password"])
            except OSError:
                return AUTH_FAILED
        code, _ = client.mail(sender)
        if code != 250:
            return SENDER_REJECTED
        code, _ = client.rcpt(recipient)
        if code not in (250, 251, 252):
            return RECIPIENT_REJECTED
        try:
            code, _ = client.data(message)
        except smtplib.SMTPDataError:
            return MESSAGE_REJECTED
        except OSError:
            return DELIVERY_UNKNOWN
        return 0 if code == 250 else MESSAGE_REJECTED
    except TimeoutError:
        return TIMEOUT
    except OSError:
        return CONNECT_FAILED
    finally:
        try:
            client.close()
        except OSError:
            pass


def main():
    try:
        raw = sys.stdin.buffer.read(16385)
        if len(raw) > 16384:
            return INVALID_REQUEST
        request = json.loads(raw)
        sender, recipient, message = prepare(request)
    except (AttributeError, KeyError, TypeError, ValueError):
        return INVALID_REQUEST
    try:
        return deliver(request["config"], sender, recipient, message)
    except Exception:
        return HELPER_FAILED


if __name__ == "__main__":
    sys.exit(main())
