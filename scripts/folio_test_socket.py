"""Small status-only daemon for Folio installer and companion tests."""
import json
import socketserver
import threading


class StatusHandler(socketserver.StreamRequestHandler):
    def handle(self):
        verb = self.rfile.readline().strip()
        self.server.requests.append(verb)
        if verb == b"capabilities":
            reply = {"capabilities": {"paths-cached-selected": 1}}
        elif verb == b"status":
            reply = {"protocol_version": 1, "accounts": [
                {"account_id": "test", "provider": "onedrive", "drive_id": "drive", "root_id": "root",
                 "label": "Drive", "mount_path": self.server.mount, "mounted": True}]}
        else:
            raise AssertionError("Unexpected socket request")
        self.wfile.write(json.dumps(reply).encode() + b"\n")


def status_socket(test, path, mount):
    path.parent.mkdir(parents=True, exist_ok=True)
    server = socketserver.UnixStreamServer(str(path), StatusHandler)
    server.mount = mount
    server.requests = []
    thread = threading.Thread(target=server.serve_forever, args=(0.01,))
    thread.start()
    test.addCleanup(server.server_close)
    test.addCleanup(thread.join)
    test.addCleanup(server.shutdown)
    return server
