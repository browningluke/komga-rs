"""Listens to the server-sent events of a user."""

import http.client
import json
import threading


class Listener(threading.Thread):
    def __init__(self, client, user):
        super().__init__(daemon=True)
        self.events, self.lock = [], threading.Lock()
        self.connection = http.client.HTTPConnection(client.host, client.port, timeout=3600)
        self.connection.request("GET", "/sse/v1/events", headers={**client.auth(user), "Accept": "text/event-stream"})
        self.response = self.connection.getresponse()
        self.start()

    def run(self):
        name, data = None, []
        try:
            while line := self.response.readline():
                line = line.decode().rstrip("\r\n")
                if line.startswith("event:"):
                    name = line[6:]
                elif line.startswith("data:"):
                    data.append(line[5:])
                elif not line:
                    # TaskQueueStatus is sent by a timer, comments are heartbeats
                    if name and name != "TaskQueueStatus":
                        with self.lock:
                            self.events.append((name, "\n".join(data)))
                    name, data = None, []
        except Exception:
            pass  # closed by the server, or at the end

    def take(self):
        with self.lock:
            events, self.events = self.events, []
        return events


def parse(events):
    return [{"event": name, "data": json.loads(data)} for name, data in events]
