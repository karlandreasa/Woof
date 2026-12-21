# Wolfs API – det Woof bygger på

Woof använder Wolfs HTTP-API över unix-socket (`WOLF_SOCKET_PATH`, i Woof
`/run/wolf/wolf.sock` på värden). Mycket av det här står inte i Wolfs dokumentation utan
har lästs ut ur källkoden (github.com/games-on-whales/wolf, `stable`, december 2026).
Sökvägar nedan är relativa till Wolfs repo. Kontrollera mot källkoden vid problem: Wolf
ändras ofta.

Hela API:t beskrivs av `GET /api/v1/openapi-schema`. Routerna finns i
`src/moonlight-server/api/unix_socket_server.cpp`, hanterarna i `api/endpoints.cpp` och
request-strukturerna i `api/api.hpp`. JSON läses med reflect-cpp (`rfl`); `std::size_t`
(session-id) skrivs som **sträng** (`events/reflectors.hpp`, `Reflector<std::size_t>`).

## Viktiga egenheter

| Egenhet | Var i Wolf | Vad Woof gör |
|---|---|---|
| **Session-id = klient-id** (`std::hash` av klientens certifikat). Sessioner utan klient får alla samma id och krockar. | `state/sessions.hpp` (`create_stream_session`), `state/config.hpp` (`get_client_id`) | Varje plats får en fast klient i `config.toml` (`[[paired_clients]] client_cert = "woof-seat-<plats>"`, `app_state_folder = "woof-<plats>"`). Wolf läser `paired_clients` med `DefaultIfMissing`, så `settings` behövs inte. Wolf måste startas om efter ändringen. |
| **Pipelines startar först efter UDP-ping** från klienten; fältet `wait_for_ping` ignoreras. | `sessions/moonlight.cpp` (`wait_for_ping`), `rtp/udp-ping.cpp` | woof-seatd skickar själv 20 byte (16 byte `rtp_secret_payload` + 4 byte sekvensnummer) till videoporten (48100) och ljudporten (48200). |
| **Pipelinesträngen formateras med namngivna argument** (`{session_id}`, `{width}` …). Positionella `{}` ger fel. | `streaming/streaming.cpp` (`start_streaming_video`) | Bara `{session_id}` används; inga andra klammerparenteser. |
| **Lobby-anslutning byter källa via elementnamn** `interpipesrc_{session_id}_video` / `_audio`. | `sessions/lobbies.cpp` (JoinLobbyEvent → `SwitchStreamProducerEvents`), `streaming/streaming.cpp` | Woofs pipelines namnger sina `interpipesrc`. Anslut till lobbyn **efter** att pipelinen startat (annars missas bytet). |
| **Producentens bildformat**: zero-copy ger CUDA/DMABuf; utan zero-copy `video/x-raw`. | `state/configTOML.cpp` (`WOLF_USE_ZERO_COPY`, `producer_buffer_caps`) | `WOLF_USE_ZERO_COPY=FALSE`; lobbyns `video_producer_buffer_caps = "video/x-raw"`. |
| **API:t startar bara appar i Moonlight-profilen** (`moonlight-profile-id`). XFCE och Steam ligger i profilen `user` i standardkonfigurationen. | `state/default/config.v7.toml`, `api/endpoints.cpp` (`AddApp` lägger alltid i Moonlight-profilen) | Woof kopierar appar dit via `apps/add` och letar själv i `profiles` efter mallar. |
| **Docker-containerns namn** blir `<runner.name>_<session- eller lobby-id>`. | `runners/docker.cpp` | Platsernas runner heter `WoofSeat-<plats>` → `podman ps --filter name=WoofSeat-<plats>_`. |
| **Konfigurationen ligger i `$HOST_APPS_STATE_FOLDER/cfg`**, inte i `/etc/wolf/cfg`: startskriptet skriver över `WOLF_CFG_FOLDER`. Wolf letar också upp mappen bland containerns monteringar för att hitta värdens sökväg ("Unable to find docker mount for path" om den saknas). | `docker/startup.sh`, `wolf.cpp` (`get_host_config`), `introspect/introspect.cpp` | Montera `/var/lib/woof/wolf` på samma sökväg i containern. Annars hamnar `config.toml`, certifikat och nyckel inne i containern (försvinner med `--rm`) och woof-seatd hittar inte `config.toml`. |
| **Lobbyns `runner_state_folder`** är relativt Wolfs bas-mapp för appdata (`HOST_APPS_STATE_FOLDER`). | `sessions/lobbies.cpp` | `woof-<plats>` → hemkatalogen sparas per plats. |

## Endpoints som används

| Endpoint | Body (det viktiga) | Svar |
|---|---|---|
| `GET /api/v1/apps` | – | `{apps: [App]}` (Moonlight-profilen). App: `title`, `id`, `icon_png_path`, `runner`, … |
| `GET /api/v1/profiles` | – | `{profiles: [{id, name, apps: [App]}]}` |
| `POST /api/v1/apps/add` | hela App-objektet | lägger i Moonlight-profilen |
| `POST /api/v1/apps/delete` | `{id}` | |
| `GET /api/v1/clients` | – | `{clients: [{client_id, app_state_folder, settings}]}` |
| `GET /api/v1/pair/pending` | – | `{requests: [{pair_secret, client_ip}]}` |
| `POST /api/v1/pair/client` | `{pair_secret, pin}` (pin = 4 siffror som sträng) | |
| `POST /api/v1/unpair/client` | `{client_id}` | |
| `POST /api/v1/sessions/add` | `{client_ip, aes_key, aes_iv, rtsp_fake_ip, video_width, video_height, video_refresh_rate, audio_channel_count, client_id?, app_id?}` | `{session_id}`. Utan `app_id`: tillfällig app med standardprofilens pipelines. |
| `POST /api/v1/sessions/start` | `{session_id, video_session: VideoSession, audio_session: AudioSession}` | se nedan |
| `POST /api/v1/sessions/stop` | `{session_id}` | |
| `GET /api/v1/sessions` | – | `{sessions: [{client_id (= session-id), …}]}` |
| `POST /api/v1/sessions/input` | `{session_id, input_packet_hex}` | Moonlight INPUT_DATA-paket, se nedan |
| `GET /api/v1/lobbies` | – | `{lobbies: [{id, name, connected_sessions: [session-id], runner, pin_required, …}]}` |
| `POST /api/v1/lobbies/create` | `{profile_id, name, icon_png_path?, multi_user, pin?: [siffror], stop_when_everyone_leaves, video_settings: {width, height, refresh_rate, wayland_render_node, runner_render_node, video_producer_buffer_caps}, audio_settings: {channel_count}, runner_state_folder, runner}` | `{lobby_id}` (väntar upp till 20 s på att compositorn startat) |
| `POST /api/v1/lobbies/join` | `{lobby_id, moonlight_session_id: "<id>", pin?: [siffror]}` | |
| `POST /api/v1/lobbies/leave` | `{lobby_id, moonlight_session_id}` | |
| `POST /api/v1/lobbies/stop` | `{lobby_id, pin?}` | |

### VideoSession / AudioSession (`events/events.hpp`)

Alla fält måste finnas (ingen `DefaultIfMissing`). `rtp_secret_payload` är
`std::array<char,16>`; Woof skickar först en talföljd och provar en sträng om Wolf vägrar.

```json
"video_session": {
  "display_mode": {"width": 1920, "height": 1080, "refreshRate": 60},
  "gst_pipeline": "interpipesrc name=interpipesrc_{session_id}_video listen-to={session_id}_video is-live=true stream-sync=restart-ts max-bytes=0 max-buffers=1 leaky-type=downstream ! videoconvert ! video/x-raw,format=BGRx ! unixfdsink socket-path=/run/woof/plats1.sock",
  "render_node": "", "session_id": "0", "port": 48100, "timeout_ms": 7000, "wait_for_ping": false,
  "packet_size": 1024, "frames_with_invalid_ref_threshold": 0, "fec_percentage": 0,
  "min_required_fec_packets": 0, "bitrate_kbps": 20000, "slices_per_frame": 1,
  "color_range": "JPEG", "color_space": "BT709", "client_ip": "127.0.0.1",
  "rtp_secret_payload": [65, 66, ...]
},
"audio_session": {
  "gst_pipeline": "interpipesrc name=interpipesrc_{session_id}_audio listen-to={session_id}_audio ... ! audioconvert ! audioresample ! pulsesink server=unix:/run/woof/pulse/native device=<utgång> sync=false",
  "session_id": "0", "encrypt_audio": false, "aes_key": "...", "aes_iv": "...", "port": 48200,
  "wait_for_ping": false, "client_ip": "127.0.0.1", "rtp_secret_payload": [...],
  "packet_duration": 5,
  "audio_mode": {"channels": 2, "streams": 1, "coupled_streams": 1, "speakers": ["FRONT_LEFT", "FRONT_RIGHT"], "bitrate": 96000, "sample_rate": 48000}
}
```

## Inmatningspaket (`sessions/input`)

Format enligt `docs/modules/protocols/pages/input-data.adoc` och structarna i
`src/moonlight-protocol/moonlight/control.hpp` (packade). Hanteras i
`src/moonlight-server/control/input_handler.cpp`.

- Huvud: `0x0206` (LE u16), längd = 8 + data (LE u16), storlek = 4 + data (**BE** u32), typ (LE u32).
- Mus relativ (`0x07`): dx, dy som **BE** i16.
- Musknapp (`0x08` ned / `0x09` upp): 1 byte (1 vänster, 2 mitten, 3 höger, 4 sida, 5 extra).
- Scroll (`0x0A`): mängd **BE** i16 två gånger + 2 nollbyte; 120 per hack. Horisontell (`0x55000001`): BE i16.
- Tangent (`0x03` ned / `0x04` upp): flags (u8), Windows-VK-kod **LE** med 0x8000 satt (Wolf maskar med 0x7fff), modifierare (u8: shift 1, ctrl 2, alt 4, meta 8), 2 nollbyte.
- Handkontroll ansluten (`0x55000004`): nummer, typ (1 = Xbox), förmågor, knappflaggor (LE u32).
- Handkontroll läge (`0x0C`): 26 byte, alla fält LE; `active_gamepad_mask` med en bit per ansluten kontroll – saknas biten kopplas kontrollen bort.

Exakta exempel finns som enhetstester i `seatd/src/packets.rs`.

## Wolfs egna virtuella enheter

Skapas med inputtino: namn börjar med "Wolf " och tillverkar-id `0xAB00` (utom DualSense
som har `0x054C`). woof-seatd hoppar över dem så att de aldrig tas över.
