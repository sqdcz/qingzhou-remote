"""Local SMTP fixture. Run with python -B server/qzoj/src/smtp_helper_test.py."""

from email import policy
from email.parser import BytesParser
import json
from pathlib import Path
import socket
import subprocess
import sys
import threading
import unittest


HELPER = Path(__file__).with_name("smtp_helper.py").read_text(encoding="utf-8")


def request(port=1):
    return {
        "config": {
            "host": "127.0.0.1",
            "port": port,
            "security": "plain",
            "username": None,
            "password": None,
            "from": "login@example.test",
            "from_name": "轻舟远程",
        },
        "to": "verified@example.test",
        "subject": "轻舟登录验证码",
        "text": "验证码：123456\nBcc: still part of the body\n.\n",
    }


def run_helper(payload):
    return subprocess.run(
        [sys.executable, "-I", "-c", HELPER],
        input=json.dumps(payload).encode("utf-8"),
        capture_output=True,
        timeout=12,
        check=False,
    )


def receive(listener, received, refusal=None, disconnect_after_data=False):
    conn, _ = listener.accept()
    with conn, conn.makefile("rb") as reader:
        conn.settimeout(6)
        conn.sendall(b"220 smtp.example.test\r\n")
        while True:
            line = reader.readline()
            if not line:
                break
            received.append(line)
            command = line.split(maxsplit=1)[0].upper()
            if command == b"EHLO":
                conn.sendall(b"250 smtp.example.test\r\n")
            elif command == b"MAIL":
                conn.sendall(b"250 accepted\r\n")
            elif command == b"RCPT":
                conn.sendall(refusal or b"250 accepted\r\n")
            elif command == b"DATA":
                conn.sendall(b"354 end with dot\r\n")
                for part in reader:
                    received.append(part)
                    if part == b".\r\n":
                        break
                if disconnect_after_data:
                    return
                conn.sendall(b"250 queued\r\n")
            else:
                conn.sendall(b"500 unexpected command\r\n")


class SmtpHelperTest(unittest.TestCase):
    def deliver(self, refusal=None, mode="plain", disconnect_after_data=False):
        received = []
        failure = []
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            listener.settimeout(6)
            payload = request(listener.getsockname()[1])
            payload["config"]["security"] = mode

            def serve():
                try:
                    receive(listener, received, refusal, disconnect_after_data)
                except Exception as error:
                    failure.append(error)

            thread = threading.Thread(target=serve, daemon=True)
            thread.start()
            result = run_helper(payload)
            thread.join(7)
        self.assertFalse(thread.is_alive())
        self.assertEqual(failure, [])
        self.assertEqual((result.stdout, result.stderr), (b"", b""))
        return result.returncode, received

    def test_single_recipient_and_utf8_text(self):
        code, received = self.deliver()
        self.assertEqual(code, 0)
        self.assertEqual(received[1:4], [
            b"mail FROM:<login@example.test>\r\n",
            b"rcpt TO:<verified@example.test>\r\n",
            b"data\r\n",
        ])
        message = BytesParser(policy=policy.default).parsebytes(b"".join(received[4:-1]))
        self.assertEqual(message["From"].addresses[0].display_name, "轻舟远程")
        self.assertEqual(message["To"].addresses[0].addr_spec, "verified@example.test")
        self.assertEqual(message["Subject"], "轻舟登录验证码")
        self.assertIsNone(message["Bcc"])
        self.assertIn("验证码：123456", message.get_content())
        self.assertIn("Bcc: still part of the body", message.get_content())

    def test_recipient_rejection_does_not_send_body(self):
        code, received = self.deliver(refusal=b"550 mailbox rejected\r\n")
        self.assertEqual(code, 15)
        self.assertEqual(len(received), 3)

    def test_disconnect_after_data_reports_unknown_delivery(self):
        code, received = self.deliver(disconnect_after_data=True)
        self.assertEqual(code, 18)
        self.assertEqual(received[-1], b".\r\n")

    def test_starttls_requires_server_support(self):
        code, received = self.deliver(mode="starttls")
        self.assertEqual(code, 12)
        self.assertEqual(len(received), 1)
        self.assertTrue(received[0].lower().startswith(b"ehlo "))

    def test_invalid_messages_do_not_open_a_connection(self):
        for key, value in (
            ("to", "verified@example.test,other@example.test"),
            ("subject", "subject\r\nBcc: other@example.test"),
            ("subject", "字" * 54),
            ("text", "x" * 4001),
        ):
            with self.subTest(key=key, value=value[:20]):
                payload = request()
                payload[key] = value
                result = run_helper(payload)
                self.assertEqual(result.returncode, 10)
                self.assertEqual((result.stdout, result.stderr), (b"", b""))

    def test_plain_requires_loopback_and_no_credentials(self):
        for update in (
            {"host": "192.0.2.1"},
            {"username": "test", "password": "fixture-only"},
        ):
            payload = request()
            payload["config"].update(update)
            self.assertEqual(run_helper(payload).returncode, 10)


if __name__ == "__main__":
    unittest.main()
