"""A model provider for tests. It speaks the wire of `openai-completions` as real providers do,
streaming with usage at the end, and answers what the title of the request asks for.

It judges nothing: it is there to show that a call left, what it carried, and what follows from
each way an answer can end.

    model_stand_in.py PORT [CERTIFICATE KEY]     as a process of its own, with TLS if named
"""

import http.server
import json
import re
import ssl
import sys
import threading
import time
import uuid


def call(name, **arguments):
    return {"name": name, "arguments": json.dumps(arguments, ensure_ascii=False)}


def deliver(note):
    return {"calls": [call("deliver", delivery={"note": note})]}


def issue(count, item="stock.bolt"):
    return {"calls": [call("issue", item=item, count=count, why="装配需要")]}


def behave(verb, value, messages, times):
    """What to say. `messages`: the conversation, `times`: calls for this title before this one."""
    prompt = messages[1]["content"]
    last = messages[-1]
    returned = json.dumps(last["content"], ensure_ascii=False)
    match verb:
        case "issue":
            if "committed" in prompt or (
                last["role"] == "tool" and "committed" in returned
            ):
                return deliver("issued")
            if "rejected" in prompt:
                return deliver("not issued")
            return issue(int(value))
        case "wrong":
            if last["role"] == "tool":
                return deliver("corrected")
            return {"calls": [call("deliver", delivery={"remark": "?"})]}
        case "look":
            # On a slow machine the turn ends between the calls, and the next one knows what was seen.
            if last["role"] == "tool" or '"earlier_turns":' in prompt:
                return deliver("seen")
            return {"calls": [call("round_input")]}
        case "twice":
            # Asks for its input first, so that there are two calls in one turn.
            if last["role"] == "tool" or '"earlier_turns":' in prompt:
                return deliver("in two calls")
            return {"calls": [call("round_input")]}
        case "nonsense":
            return {"text": "I would rather talk about the weather."}
        case "written":
            return {"text": '```json\n{"note": "written"}\n```'}
        case "long":
            return {"text": '{"note": "', "finish": "length"}
        case _:
            return deliver("done")


def serve(handler, certificate=None, port=0, start=True):
    """A server of this machine, or with TLS one that others can reach."""

    class Server(http.server.ThreadingHTTPServer):
        daemon_threads = True

        def handle_error(self, *_):
            """A caller that was killed is what these tests are about."""

    server = Server(("0.0.0.0" if certificate else "127.0.0.1", port), handler)
    if certificate:
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(*certificate)
        server.socket = context.wrap_socket(server.socket, server_side=True)
    if start:
        threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


class Provider:
    """`calls` holds what arrived. `hold` keeps answers back until it is set."""

    def __init__(self, port=0, certificate=None):
        self.calls = []
        self.lock = threading.Lock()
        self.hold = threading.Event()
        self.hold.set()
        self.status = None
        provider = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def do_GET(self):
                self.send(200, json.dumps(provider.calls))

            def do_POST(self):
                body = self.rfile.read(int(self.headers["Content-Length"]))
                provider.serve(self, json.loads(body))

            def send(self, status, text, kind="application/json", **headers):
                data = text.encode()
                self.send_response(status)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(data)))
                for name, value in headers.items():
                    self.send_header(name.replace("_", "-"), value)
                self.end_headers()
                self.wfile.write(data)

        self.server = serve(Handler, certificate, port, start=False)
        self.port = self.server.server_address[1]
        self.url = f"http://127.0.0.1:{self.port}/v4"

    def start(self):
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        return self

    def of(self, title):
        with self.lock:
            return [c for c in self.calls if c["title"] == title]

    def serve(self, handler, sent):
        prompt = sent["messages"][1]["content"]
        if isinstance(prompt, list):
            prompt = "".join(part["text"] for part in prompt)
            sent["messages"][1]["content"] = prompt
        title = re.search(r'"title": "([^"]*)"', prompt)[1]
        verb, _, value = title.partition(" ")
        with self.lock:
            times = len([c for c in self.calls if c["title"] == title])
            self.calls.append(
                {
                    "title": title,
                    "path": handler.path,
                    "authorization": handler.headers["Authorization"],
                    "body": sent,
                    "at": time.time(),
                }
            )
        if verb == "sleep":
            time.sleep(float(value.split()[0]))
        self.hold.wait()
        if self.status:
            return handler.send(self.status, '{"error":{"message":"busy"}}')
        if verb == "limited" and times < int(value):
            refusal = '{"error":{"code":"1302","message":"rate limit"}}'
            return handler.send(429, refusal, Retry_After="1")
        if verb == "broken":
            handler.send_response(200)
            handler.send_header("Content-Type", "text/event-stream")
            handler.send_header("Content-Length", "100000")
            handler.end_headers()
            handler.wfile.write(b'data: {"choices":[{"delta":{"content":"par')
            handler.close_connection = True
            return None
        answer = behave(verb, value, sent["messages"], times)
        return handler.send(200, stream(sent, answer), "text/event-stream")


def stream(sent, answer):
    head = {
        "id": "chat-" + uuid.uuid4().hex,
        "object": "chat.completion.chunk",
        "created": int(time.time()),
        "model": sent["model"],
    }
    deltas = [{"role": "assistant", "content": ""}]
    text = answer.get("text", "")
    deltas += [{"content": text[i : i + 9]} for i in range(0, len(text), 9)]
    for index, tool in enumerate(answer.get("calls", [])):
        first = {"name": tool["name"], "arguments": ""}
        deltas.append(
            {
                "tool_calls": [
                    {
                        "index": index,
                        "id": "call_" + uuid.uuid4().hex[:8],
                        "type": "function",
                        "function": first,
                    }
                ]
            }
        )
        written = tool["arguments"]
        for i in range(0, len(written), 9):
            part = {"index": index, "function": {"arguments": written[i : i + 9]}}
            deltas.append({"tool_calls": [part]})
    finish = answer.get("finish") or ("tool_calls" if "calls" in answer else "stop")
    chunks = [
        {"choices": [{"index": 0, "delta": delta, "finish_reason": None}]}
        for delta in deltas
    ]
    chunks.append({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]})
    usage = {
        "prompt_tokens": 1000,
        "completion_tokens": 50,
        "total_tokens": 1050,
        "prompt_tokens_details": {"cached_tokens": 200},
    }
    chunks.append({"choices": [], "usage": usage})
    lines = [json.dumps({**head, **chunk}, ensure_ascii=False) for chunk in chunks]
    return "".join(f"data: {line}\n\n" for line in [*lines, "[DONE]"])


if __name__ == "__main__":
    Provider(int(sys.argv[1]), sys.argv[2:4] or None).server.serve_forever()
