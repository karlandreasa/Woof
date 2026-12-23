#!/usr/bin/env python3
"""Låtsas-Wolf för integrationstester av woof-seatd.

Svarar på de delar av Wolfs API som woof-seatd använder (unix-socket, HTTP/1.1, JSON),
med samma fältnamn som riktiga Wolf (se docs/WOLF-API.md). Loggar varje anrop till
$MOCK_LOG så att testskriptet kan kontrollera vad woof-seatd skickade.

Användning: mock_wolf.py <socket> <wolf-config.toml> <videoport> <ljudport>
Testkontroll: GET /mock/moonlight ansluter en låtsas-Moonlight-session till första lobbyn.
"""
import json, os, re, socket, sys, threading, time, tomllib, uuid

SOCK, CFG, VPORT, APORT = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
LOG = open(os.environ.get("MOCK_LOG", "/dev/null"), "a", buffering=1)

def log(*a):
    print(*a, file=LOG)

RUNNER = {"type": "docker", "mounts": [], "devices": [], "ports": [],
          "base_create_json": "{\n \"HostConfig\": {\"IpcMode\":\"host\"}\n}\n\\\n"}
XFCE = {"title": "Desktop (xfce)", "id": "x1", "icon_png_path": "xfce.png",
        "runner": dict(RUNNER, name="WolfXFCE", image="ghcr.io/games-on-whales/xfce:fedora",
                       env=["GOW_REQUIRED_DEVICES=/dev/input/*"])}
STEAM = {"title": "Steam", "id": "s1",
         "runner": dict(RUNNER, name="WolfSteam", image="ghcr.io/games-on-whales/steam:fedora",
                        env=["RUN_SWAY=true"])}
MOON = [{"title": "Wolf UI", "id": "1", "runner": {"type": "docker", "image": "ghcr.io/games-on-whales/wolf-ui"}}]
SESSIONS, LOBBIES, APPS, GAMMAL = set(), {}, {}, []

def udp(port):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("127.0.0.1", port))
    while True:
        d, _ = s.recvfrom(100)
        log("PING", port, len(d))

def clients():
    try:
        pc = tomllib.load(open(CFG, "rb")).get("paired_clients", [])
    except FileNotFoundError:
        pc = []
    return [{"client_id": str(abs(hash(c["client_cert"])) % 10**9), "app_state_folder": c["app_state_folder"]} for c in pc]

def handle(c):
    data = b""
    while b"\r\n\r\n" not in data:
        chunk = c.recv(4096)
        if not chunk:
            return
        data += chunk
    head, body = data.split(b"\r\n\r\n", 1)
    m = re.search(rb"Content-Length: (\d+)", head)
    n = int(m.group(1)) if m else 0
    while len(body) < n:
        body += c.recv(4096)
    line = head.split(b"\r\n")[0].decode()
    path = line.split()[1]
    j = json.loads(body) if body else {}
    log("REQ", line, json.dumps(j)[:400], j.get("runner_state_folder", "") and json.dumps(j["runner_state_folder"]))
    resp, code = {"success": True}, 200
    if path == "/api/v1/apps":
        resp["apps"] = MOON
    elif path == "/api/v1/profiles":
        resp["profiles"] = [{"id": "moonlight-profile-id", "apps": MOON}, {"id": "user", "apps": [XFCE, STEAM]}]
    elif path == "/api/v1/apps/add":
        log("APP-ADD", j["title"])
        MOON.append(j)
    elif path == "/api/v1/apps/delete":
        MOON[:] = [a for a in MOON if a["id"] != j["id"]]
    elif path == "/mock/gammal":  # en Wolf utan clients/add
        GAMMAL.append(1)
    elif path == "/api/v1/clients/add" and not GAMMAL:
        t = open(CFG).read().replace("paired_clients = []\n", "")
        open(CFG, "w").write(t + f'\n[[paired_clients]]\nclient_cert = "{j["client_cert"]}"\napp_state_folder = "{j["app_state_folder"]}"\n')
    elif path == "/api/v1/clients/add":
        resp, code = {"success": False, "error": "Not found"}, 404
    elif path == "/api/v1/clients":
        resp["clients"] = clients()
    elif path == "/api/v1/sessions/add":
        assert "client_id" in j, "sessions/add utan client_id"
        assert MOON, "sessions/add med tom Moonlight-lista (riktiga Wolf hänger sig)"
        resp["session_id"] = j["client_id"]
    elif path == "/api/v1/sessions/start":
        pipe = j["video_session"]["gst_pipeline"]
        assert "name=interpipesrc_{session_id}_video" in pipe, "interpipesrc saknar namn"
        sp = re.search(r"(?:socket-path|address)=(\S+)", pipe).group(1)
        def create():
            time.sleep(0.5)
            try:
                os.unlink(sp)
            except FileNotFoundError:
                pass
            socket.socket(socket.AF_UNIX).bind(sp)
            log("VIDEO-SOCKET", sp)
        threading.Thread(target=create, daemon=True).start()
        SESSIONS.add(j["session_id"])
    elif path == "/api/v1/sessions":
        resp["sessions"] = [{"client_id": s, "app_id": APPS.get(s), "video_width": 1600, "video_height": 900, "video_refresh_rate": 60} for s in SESSIONS]
    elif path == "/api/v1/sessions/stop":
        SESSIONS.discard(j["session_id"])
    elif path == "/api/v1/sessions/input":
        bytes.fromhex(j["input_packet_hex"])
    elif path == "/api/v1/lobbies":
        resp["lobbies"] = [{"id": k, "name": v["name"], "connected_sessions": v["conn"], "runner": v["runner"]}
                           for k, v in LOBBIES.items()]
    elif path == "/api/v1/lobbies/create":
        lid = str(uuid.uuid4())[:8]
        LOBBIES[lid] = {"name": j["name"], "conn": [], "runner": j["runner"], "pin": j.get("pin")}
        resp["lobby_id"] = lid
        log("LOBBY-CREATE", lid, j["name"], json.dumps(j["video_settings"]), "pin", j.get("pin"))
    elif path == "/api/v1/lobbies/join":
        lb = LOBBIES.get(j["lobby_id"])
        if lb is None or lb["pin"] != j.get("pin"):
            code, resp = 500, {"success": False, "error": "Invalid PIN or lobby"}
        else:
            lb["conn"].append(j["moonlight_session_id"])
    elif path == "/api/v1/lobbies/resize":
        lb = LOBBIES.get(j["lobby_id"])
        if GAMMAL or lb is None or lb["pin"] != j.get("pin"):
            code, resp = 500, {"success": False, "error": "Invalid PIN or lobby"}
        else:
            log("RESIZE", lb["name"], f'{j["width"]}x{j["height"]}@{j["refresh_rate"]}')
    elif path == "/api/v1/lobbies/leave":
        lb = LOBBIES.get(j["lobby_id"])
        if lb and j["moonlight_session_id"] in lb["conn"]:
            lb["conn"].remove(j["moonlight_session_id"])
    elif path == "/api/v1/lobbies/stop":
        lb = LOBBIES.get(j["lobby_id"])
        if lb is None or lb["pin"] != j.get("pin"):
            code, resp = 500, {"success": False, "error": "Invalid PIN"}
        else:
            LOBBIES.pop(j["lobby_id"])
            log("LOBBY-STOP", j["lobby_id"])
    elif path == "/api/v1/pair/pending":
        resp["requests"] = [{"pair_secret": "abc", "client_ip": "192.168.1.50"}]
    elif path == "/api/v1/pair/client":
        log("PAIRED", json.dumps(j))
    elif path.startswith("/mock/start/"):
        # En Moonlight-klient startar appen med den titeln (utan att anslutas till någon lobby).
        title = path.rsplit("/", 1)[1].replace("%20", " ")
        APPS["777"] = next(a["id"] for a in MOON if a["title"] == title)
        SESSIONS.add("777")
    elif path.startswith("/mock/logout/"):
        # Någon loggar ut i skrivbordet: containern avslutas och lobbyn försvinner.
        for k in [k for k, v in LOBBIES.items() if v["name"] == path.rsplit("/", 1)[1].replace("%20", " ")]:
            LOBBIES.pop(k)
    elif path == "/mock/moonlight":
        lid = list(LOBBIES)[0]
        LOBBIES[lid]["conn"].append("999")
        SESSIONS.add("999")
        resp["lobby"] = LOBBIES[lid]["name"]
    b = json.dumps(resp).encode()
    c.sendall(f"HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {len(b)}\r\n\r\n".encode() + b)
    c.close()

def main():
    for p in (VPORT, APORT):
        threading.Thread(target=udp, args=(p,), daemon=True).start()
    try:
        os.unlink(SOCK)
    except FileNotFoundError:
        pass
    srv = socket.socket(socket.AF_UNIX)
    srv.bind(SOCK)
    srv.listen(32)
    while True:
        c, _ = srv.accept()
        threading.Thread(target=handle, args=(c,), daemon=True).start()

main()
