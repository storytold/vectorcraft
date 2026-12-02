"""Exercise PdfCraft's actual typed-printer dialog over a private IPPS connection."""
from contextlib import ExitStack
from hashlib import sha256
import http.server
from importlib.util import module_from_spec, spec_from_file_location
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading

PDF = (
    b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n"
    b"2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1/MediaBox[0 0 200 200]>>endobj\n"
    b"3 0 obj<</Type/Page/Parent 2 0 R>>endobj\ntrailer<</Root 1 0 R/Size 4>>\n%%EOF\n"
)
GET_JOB_ATTRIBUTES = 9
A4 = "iso_a4_210x297mm"
ROUTE = "/ipp/pdfcraft"


def fixture_module(path):
    spec = spec_from_file_location("shared_fixture", path)
    fixture = module_from_spec(spec)
    spec.loader.exec_module(fixture)
    return fixture


def printer_class(fixture):
    class Printer(fixture.Printer):
        def do_POST(self):
            body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
            operation = int.from_bytes(body[2:4], "big")
            server = self.server
            server.requests.append((self.path, operation))
            if not all((
                self.path == ROUTE,
                self.headers.get("Content-Type") == "application/ipp",
                self.headers.get("Authorization") is None,
                len(body) >= 8,
                fixture.attr(0x45, "printer-uri", server.uri) in body,
                self.connection.version() in ("TLSv1.2", "TLSv1.3"),
            )):
                self.send_error(400, "unexpected recipient, transport or request")
                return

            if operation == fixture.GET_ATTRIBUTES:
                group = 4
                attributes = [
                    fixture.attr(0x42, "printer-name", "Private PdfCraft fixture"),
                    fixture.int_attr(0x23, "printer-state", 3),
                    fixture.attr(0x44, "printer-state-reasons", "none"),
                    fixture.attr(0x22, "printer-is-accepting-jobs", b"\x01"),
                    fixture.int_attr(0x23, "operations-supported", fixture.PRINT_JOB),
                    fixture.int_attr(0x23, "", fixture.GET_ATTRIBUTES),
                    fixture.int_attr(0x23, "", GET_JOB_ATTRIBUTES),
                    fixture.attr(0x49, "document-format-supported", "application/pdf"),
                    fixture.attr(0x44, "media-supported", A4),
                ]
            elif operation == fixture.PRINT_JOB:
                if server.documents or not body.endswith(b"\x03" + PDF) or fixture.attr(0x44, "media", A4) not in body:
                    self.send_error(400, "expected exactly one A4 document")
                    return
                server.documents.append(body[-len(PDF):])
                group = 2
                attributes = [fixture.int_attr(0x21, "job-id", 317), fixture.int_attr(0x23, "job-state", 3)]
            elif operation == GET_JOB_ATTRIBUTES and fixture.int_attr(0x21, "job-id", 317) in body:
                group = 2
                attributes = [
                    fixture.int_attr(0x21, "job-id", 317),
                    fixture.int_attr(0x23, "job-state", 9),
                    fixture.int_attr(0x21, "job-impressions-completed", 1),
                    fixture.attr(0x44, "job-state-reasons", "none"),
                ]
            else:
                self.send_error(400, "unexpected operation or job")
                return

            reply = fixture.response(body, group, attributes)
            self.send_response(200)
            self.send_header("Content-Type", "application/ipp")
            self.send_header("Content-Length", str(len(reply)))
            self.end_headers()
            self.wfile.write(reply)

    return Printer


def verify(fixture, binary, output):
    with tempfile.TemporaryDirectory(prefix="pdfcraft-ipps-") as directory, ExitStack() as stack:
        root, key = fixture.make_roots(Path(directory))
        tls = fixture.make_tls(Path(directory), root, key, "127.0.0.1")
        server = stack.enter_context(http.server.ThreadingHTTPServer(("127.0.0.1", 0), printer_class(fixture)))
        server.socket = tls.wrap_socket(server.socket, server_side=True)
        server.uri = f"ipps://127.0.0.1:{server.server_port}{ROUTE}"
        server.requests = []
        server.documents = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        stack.callback(server.shutdown)
        env = dict(os.environ, SSL_CERT_FILE=str(root), PDFCRAFT_TYPED_IPPS_FIXTURE=server.uri)
        result = subprocess.run(
            [binary, "network_glue::tests::", "--test-threads=1", "--nocapture"],
            env=env, timeout=90, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        print(result.stdout)
        result.check_returncode()
        assert "typed_ipps_fixture_preserves_queue_and_consent ... ok" in result.stdout, result.stdout
        assert server.documents == [PDF], server.requests
        assert [operation for _, operation in server.requests] == [
            fixture.GET_ATTRIBUTES, fixture.GET_ATTRIBUTES, fixture.GET_ATTRIBUTES,
            fixture.PRINT_JOB, GET_JOB_ATTRIBUTES,
        ], server.requests
        assert all(path == ROUTE for path, _ in server.requests), server.requests
        output.mkdir()
        (output / "pdfcraft-typed-ipps.pdf").write_bytes(server.documents[0])
        digest = sha256(server.documents[0]).hexdigest()
        (output / "SHA256SUMS").write_text(f"{digest}  pdfcraft-typed-ipps.pdf\n", encoding="ascii")
        print(f"Captured one consented A4 PDF over TLS at {ROUTE}. SHA-256 {digest}")


if __name__ == "__main__":
    verify(fixture_module(sys.argv[1]), sys.argv[2], Path(sys.argv[3]))
