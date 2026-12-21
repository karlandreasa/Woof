# Woof – arbetslogg

Den här filen gör att arbetet kan tas upp igen i en ny chatt (oavsett Claude-plan) eller av
någon annan. Den uppdateras efter varje arbetsrunda.

**Fortsätta i en ny chatt:** "Läs `docs/ARBETSLOGG.md` och `README.md` i
karlandreasa/Woof och fortsätt där vi slutade."

Senast uppdaterad: 2026-12-21

---

## Mål (som Andreas formulerat dem)

- En portabel USB-SSD (och Proxmox-VM med eget grafikkort) som gör en dator till flera helt
  separata skrivbord: egen skärm, egna tangentbord/möss/handkontroller, eget ljud, egen
  MAC/IP i nätverket och full kontakt med värden.
- Bygger på Wolf (Games on Whales), helst som tillägg i stället för fork.
- Vanlig datorkänsla: fönster som går att flytta, ändra storlek, maximera, minimera, Alt+Tab.
  Ingen kiosk. Hellre helt skrivbord (XFCE) och spel därifrån.
- Varje skrivbord ska kunna visas lokalt, via Moonlight eller båda; lokal visning ska kunna
  slås av/på i farten. Datorn ska kunna köras utan skärm (bara Moonlight).
- Allt styrs från ett webbgränssnitt (nås via LAN/Tailscale, inte internet).
- Svenska som standard. Ctrl+Alt+Del ska fungera. Uppdateringar nattetid utan att störa.
- Nvidia i första hand, men ska fungera på AMD/Intel och hybrid-laptops (MUX, APU + Nvidia).

## Hur det är byggt (och varför)

| Beslut | Varför |
|---|---|
| bootc-avbildning, bas `ghcr.io/ublue-os/silverblue-main:44` + `akmods-nvidia-open:main-44` | uBlue slutade bygga `base-nvidia` (nov 2026) och `base-main` (dec 2026). Deras image-template rekommenderar silverblue-main + akmods. Kärnan måste matcha akmods. GNOME finns med men används inte (gdm avstängd). |
| Värden kör osynlig Sway (`woof-sway.service`, kiosk-mönster med PAMName=login) | Inget KDE/GNOME som äger skärmarna → inga problem med att "låna" skärmar (DRM-lease) eller att musen glider över. greetd valdes bort p.g.a. SELinux-risk på Fedora. |
| Varje plats = en Wolf-**lobby** (`/api/v1/lobbies/create`, `stop_when_everyone_leaves=false`) | Skrivbordet lever oavsett vem som tittar. Lokal visning och Moonlight ansluter till samma lobby. woof-seatd kan startas om utan att skrivborden stängs. |
| Lokal visning = Wolf-session (`sessions/add` + `sessions/start`) som ansluts till lobbyn | Bildpipelinen är egen: `interpipesrc name=interpipesrc_{session_id}_video ...` → `unixfdsink` → visare (`gst-launch ... waylandsink`) i helskärm på rätt Sway-skärm. Namnet på interpipesrc krävs för att Wolf ska kunna byta källa vid lobby-anslutning. |
| Wolf startar pipelines först efter UDP-"ping" | Ignorerar `wait_for_ping`. woof-seatd skickar själv ping (16 byte hemlighet + 4 byte sekvens) till 48100/48200. |
| `WOLF_USE_ZERO_COPY=FALSE` | Lokala skärmar behöver bildrutor i vanligt minne (`video/x-raw`). Kostar lite CPU. |
| Fast "parad klient" per plats i Wolfs `config.toml` (`woof-seat-<plats>`) | Wolf sätter session-id = klient-id; utan unika klienter krockar platserna. |
| Inmatning: EVIOCGRAB på värden → Moonlight-paket → `sessions/input` | Wolfs virtuella enheter används; tangentkoder Linux→Windows VK från inputtino (`seatd/src/keymap.rs`). Handkontroller som Xbox via CONTROLLER_ARRIVAL/MULTI. |
| Ljud: lobbyns ljud → `pulsesink` mot värdens PipeWire via `/run/woof/pulse/native` | PipeWire för användaren `woof` lyssnar även där (conf.d). Automatisk koppling skärm→HDMI-ljud via skärmens modellnamn. |
| Nätverk: macvlan `woof-lan` + DHCP (netavark-dhcp-proxy) + värd-shim `woof-shim` (NetworkManager) | Egen MAC/IP per skrivbord och värden når dem. På wifi: NAT (wifi godtar inte flera MAC). Fast MAC per plats (hash av namnet). |
| Egna appavbildningar `woof-xfce`, `woof-steam` | Fedoras containrar saknar översättningar (`%_install_langs`); lägger till språk, xfce4-taskmanager, Alt+Tab/Ctrl+Shift+Esc i Steam Big Picture (Sway config.d). |
| Uppdateringar sköts av woof-seatd | `bootc upgrade` + `podman auto-update` + pull av appavbildningar, i tidsfönster, bara om ingen använt datorn på 30 min. Basens egna auto-uppdateringar avstängda. |
| Dedup: btrfs + zstd + bees | Installationen (`install-to-ssd.sh`) och qcow2 formaterar btrfs. bees styrs av woof-seatd (`beesd@<UUID>`). |
| Systembygget hoppar över ändringar i `*.md`, `docs/**`, `seatd/tests/**` | Ändringar i dokumentation och tester ska inte ge en ny systemavbildning (och därmed en uppdatering) i onödan. |
| Diskbygget körs på Ubuntu 24.04, artefakter `woof-qcow2` och `woof-anaconda-iso` | Ubuntu 26.04 nekar osbuilds monteringar (ublue-os/image-template#269). Mallens artefakter hade samma namn och skrev över varandra. qcow2-storleken anges med `customizations.disk` eftersom `customizations.filesystem` inte fungerar med btrfs. |
| zstd-komprimering slås på vid start (`prepare.sh`: `mount -o remount,compress=zstd:1 /var` om btrfs och inte redan komprimerat) | ISO-installationen sätter inte komprimering själv. Remount påverkar hela filsystemet. Ingen kärnparameter i avbildningen, eftersom den skulle göra att andra filsystem inte går att montera. Ingen komprimering i efterhand (`btrfs defrag` tar bort dedup-delningen). |
| Nvidia-enheter till Wolf via `/run/woof/wolf-devices.env` (`PodmanArgs=$WOOF_WOLF_DEVICES`), inte `AddDevice=-…` | Quadlet avgör `-` ("finns enheten?") när tjänsten genereras, före Nvidia-drivrutinen, och tar då bort enheterna. `prepare.sh` körs före Wolf och vet vilka som finns; på AMD/Intel blir variabeln tom. |
| Prova direkt på maskinen över SSH, testpaket som reserv | Andreas beslut 2026-12-21: att hämta ett testpaket för varje prov är ett onödigt steg. Ändringar går in i repot först när de fungerar och är godkända. |
| Testpaket för snabba provningar | *Build testpaket* (några minuter) packar woof-seatd + `system_files` (utom `/etc/woof`). Knappen *Hämta testpaket* kör `usr/libexec/woof/testpaket` (inbäddat i woof-seatd, via `systemd-run` så att det överlever omstart av woof-seatd): bara ändrade filer, `/usr` via `bootc usr-overlay`, Quadlet i `/run/containers/systemd`, bara berörda tjänster startas om. Gäller till omstart. Andreas ville slippa vänta på hela systembygget vid varje ändring; en vanlig build per runda gör ändringarna permanenta. |

## Status

- **Byggs:** systemavbildning, appavbildningar, testpaket och diskavbildningar (ISO ca 5,1 GB, qcow2 ca 4,6 GB) byggs grönt i GitHub Actions.
- **Testat:** enhetstester (20 st), integrationstester mot låtsas-Wolf/låtsas-Sway
  (lobbies, lokal av/på, Moonlight-koppla-från, parning, inloggning, återanvändning av lobby
  efter omstart, omstart av lobby vid ändrad upplösning), testpaket-skriptet mot låtsad rot,
  skript lintade.
- **Första provkörningen (2026-12-21), Proxmox-VM med genomkopplat RTX 3060**, installerad
  med ISO:n:
  - Fungerar: installation, start, Sway, webbgränssnittet, att skärmarna hittas (efter att
    Secure Boot stängts av; med Secure Boot på laddades inte Nvidia-drivrutinen).
  - Testpaket d453b4f (Nvidia-enheter, Wolfs konfigurationsmapp, woof-network) inlagt
    2026-12-21: **första skrivbordet startar.** Wolf UI visades lokalt på DP-3, Wolf kodar med
    Nvidia (`nvcodec` för H.264/H.265; AV1 i mjukvara), `woof-network` lyckas (läge woof-lan),
    `config.toml` och platsernas klienter sparas på värden. XFCE
    (`ghcr.io/games-on-whales/xfce:fedora`) startade i 3440×1440; första försöket stängdes
    efter ~8 s av okänd anledning (containern togs bort med loggen), andra körs. Xwayland i
    XFCE-containern loggar `BUG: pointer_enter_count == 0` (varning, inte krasch).
  - Inte provat än: omstart av datorn med testpaketet inbyggt i systemavbildningen (Nvidia-
    rättelsen gäller framför allt uppstarten), inmatning, ljud, Moonlight.
- **XFCE kraschar** (hittat 2026-12-21, inte rättat): `games-on-whales/xfce:fedora` (Fedora 45)
  laddar ikoner med glycin, som kör bildladdarna i en `bwrap`-sandlåda. I containern
  fungerar inte `bwrap` ("setuid use of bubblewrap is not supported") och glycins egen
  kontroll missar det. Ikoner saknas, xfce4-panel, xfdesktop, skärmsläckaren och till sist
  xfce4-session kraschar (SIGABRT via GTK/libwnck), så skrivbordet startas om gång på gång.
  **Förslag:** woof-seatd sätter `GLYCIN_DISABLE_SANDBOX=i-know-the-risks` i alla skrivbords
  miljö (som `LANG`/`XKB_*`), finns i glycin-core/src/util.rs.
- **Laggig lokal bild** (25–30 bilder/s, fördröjd mus) i 3440×1440: processorn räcker inte.
  Wolf ~150 % CPU (bilden kopieras från grafikkortet till minnet och konverteras på
  processorn, eftersom `WOLF_USE_ZERO_COPY=FALSE` och lobbyns `video/x-raw`), `bees` ~90 %
  (går igenom nyhämtade avbildningar), Sway ~35 %. Antagandet "kostar lite CPU" i
  besluten nedan stämmer inte vid hög upplösning.
- **Nästa steg (plan, inte godkänd än):**
  1. glycin-rättelsen ovan; 2. bees bara när datorn inte används (som uppdateringarna);
  3. prov på VM:en: extra lobby via Wolfs API med `video_producer_buffer_caps` DMABuf
     (bilden stannar i grafikkortets minne) och en egen visare, inklusive urkoppling och
     inkoppling av skärmen. Okänt om Wolfs compositor kan lämna DMABuf på Nvidia (med
     zero-copy använder Wolf annars CUDA-minne). Om det fungerar: DMABuf när skärm och
     rendering sitter på samma kort, kopiering som reserv (hybrid-laptops), och
     skärmbevakningen (punkt 1 nedan) behövs samtidigt, eftersom visaren måste stängas
     snyggt när skärmen försvinner.
  - **Arbetssätt från 2026-12-22:** prova direkt på maskinen över SSH (se AGENTS.md);
    testpaket bara som reserv. In i repot först när det fungerar och Andreas godkänt.
    Pusha med `[skip ci]` tills Andreas vill bygga systemavbildningen (som ändå byggs
    varje natt 10:05 UTC).
- **Inte testat på hårdvara:** lokala skrivbord, Moonlight, ljud, handkontroller, nätverket
  (macvlan/shim/DHCP), ström, uppdateringar, dedup, testpaketet.
- Webbgränssnitt: port 8090, standardinloggning `admin` / `JesusRules!` (ändras i GUI).
- **Testa själv:** `seatd/tests/run-integration.sh` (efter `cargo build --release`) kör
  integrationstesterna mot låtsas-Wolf (`seatd/tests/mock_wolf.py`) och låtsas-Sway
  (`seatd/tests/fake-swaymsg`); körs även i GitHub Actions. Miljövariablerna
  `WOOF_STATE_DIR` och `WOOF_RUN_DIR` flyttar woof-seatds filer från `/var/lib/woof` och
  `/run/woof`.
- **Wolfs API:** egenheter och fält som Woof bygger på finns i `docs/WOLF-API.md`.
- **För AI-assistenter:** `AGENTS.md` beskriver arbetssätt, struktur och hur man testar.

## Nästa runda (beställt, inte påbörjat)

Feedback och önskemål från första provkörningen:
- **Värdnamn `woof`** i stället för Fedoras standard.
- **AirPlay 2-mottagare per plats:** shairport-syncs officiella avbildning (AirPlay 2 + NQPTP
  + Avahi inbyggt) som container bredvid platsen, i platsens nätverk (egen IP krävs för
  NQPTP) och med platsens ljud. Namnet följer platsens namn, kan slås på/av per plats i
  webbgränssnittet, syns som eget program med eget reglage i skrivbordets ljudmixer. På
  wifi (NAT) kan bara en plats vara mottagare.

- Gjort (testpaket): **skrivbordsavbildningen hämtas innan skrivbordet skapas** (woof-seatd
  kör `podman pull` i bakgrunden, platsen visar "hämtar skrivbordet…"). Wolf väntar bara ~20 s
  vid `lobbies/create`.
- Gjort (testpaket): **SSH** i webbgränssnittet (Inställningar): publika nycklar för root,
  på/av. För felsökning, t.ex. med Claude Code; gästagenten är inlåst av SELinux och kan
  inte läsa loggar eller starta om tjänster.
- Rättat i testpaket (provat, fungerar): **"Lobby setup timed out"** hade tre orsaker:
  1. Wolf-containern fick inga `/dev/nvidia*` (CUDA "no device", EGL misslyckas, Wolfs
     compositor kraschar). Quadlet avgör `AddDevice=-…` när tjänsten genereras tidigt i
     uppstarten, innan enheterna finns, och tar då bort dem. Nu skriver `prepare.sh`
     `/run/woof/wolf-devices.env` och `wolf.container` använder `$WOOF_WOLF_DEVICES`.
  2. Wolfs konfiguration hamnade inne i containern (`$HOST_APPS_STATE_FOLDER/cfg`, men
     mappen var monterad som `/etc/wolf`) och försvann vid omstart; woof-seatd hittade inte
     `config.toml`. Nu monteras `/var/lib/woof/wolf` på samma sökväg.
  3. `woof-network` misslyckades vid varje start: Podman 5 sparar nätverkskortet i
     `.NetworkInterface`, inte `.Options.parent`, så `woof-lan` skapades om och krockade.
- **Upplösning:** föreslå skärmens egen upplösning i stället för 1920×1080; utan skärm
  (eller när den kopplas bort) 1920×1080.
- **Varning om Secure Boot** (förslag): med Secure Boot på laddas inte Nvidia-drivrutinen och
  Sway kör på firmware-bildbufferten ("Unknown"-skärm). Hände vid första provkörningen.
- Rättat direkt: *Starta om skrivbordet* var gråad just när platsen stoppats efter fel.

Sedan tidigare:

1. **Skärmbevakning:** reagera på skärmar som kopplas in/ur (även MUX-byte) – flytta,
   starta eller pausa lokal visning automatiskt.
2. **Grafikkort per plats**, oberoende av fysisk skärm. Lägen: Automatiskt / visst kort /
   Ingen styrning. Sätter lobbyns `wayland_render_node`/`runner_render_node` och
   PRIME-variabler (`__NV_PRIME_RENDER_OFFLOAD`, `__GLX_VENDOR_LIBRARY_NAME`,
   `__VK_LAYER_NV_optimus`, `DRI_PRIME`/`MESA_VK_DEVICE_SELECT`) i runnern.
3. **Val av kodningskort för Moonlight** (`WOLF_ENCODER_NODE`), t.ex. Intel QuickSync.
4. **Visa VRAM/RAM-användning** och varna när det börjar bli fullt.
5. Ev. välja Sways huvudkort (`WLR_DRM_DEVICES`) automatiskt efter var skärmarna sitter.
6. **Ta bort support@servand.se** ur README och AGENTS.md (behövs inte av licensskäl –
   Apache-2.0 kräver ingen kontaktadress). SERVAND.se står kvar som upphov. Lägg inte till
   adressen i nya filer om den inte specifikt behövs av licensskäl.

## Idéer för senare (inte beställda)

- Grafikläge för MUX (envycontrol/supergfxctl), "gäller efter omstart".
- Utökat skrivbord över flera skärmar för en plats (kräver ändringar i Wolf: flera
  utgångar i gst-wayland-display, en ström per utgång) – "fas 2".
- Ta en skärm med kortkommando (t.ex. Super+Ctrl+siffra).
- Webbkamera och mikrofon per plats, vibration i handkontroller.
- Direkt dma-buf-väg mellan kort i stället för via minne (prestanda).
- Frysa oanvända platser (`podman pause`).

## Kända begränsningar

Se README → "Kända begränsningar".

## Rundor

| Datum | Runda |
|---|---|
| 2026-12-20 | Prototyp: bootc-avbildning, woof-seatd (bild + inmatning till lokala skärmar). |
| 2026-12-20 | Fas 1: webbgränssnitt, ljud, handkontroller, sparad hemkatalog, svenska, eget nätverk, Ctrl+Alt+Del, appavbildningar. |
| 2026-12-21 | Lobbies (lokalt + Moonlight), utan skärm, PIN, parning och inloggning i GUI, ström/WoL, uppdateringar, dedup, snabbtest. |
| 2026-12-21 | Dokumentation för fortsatt arbete: AGENTS.md, docs/WOLF-API.md, integrationstester i repot och i CI. |
| 2026-12-21 | Systembygget körs inte längre vid ändringar i bara dokumentation och tester. |
| 2026-12-21 | Diskbygget rättat (ISO och qcow2 byggs), README: installation bredvid Windows med ISO. |
| 2026-12-21 | zstd-komprimering vid start när systemdisken är btrfs; nya avbildningar och ISO byggda. |
| 2026-12-21 | Testpaket: snabb provning av woof-seatd + skript och systemfiler från webbgränssnittet. Första provkörning i Proxmox påbörjad. |
| 2026-12-21 | Provkörning: Secure Boot-miss rättad, knapprättelse, hämtning före skrivbord, SSH i webbgränssnittet. |
| 2026-12-21 | Felsökning via SSH: Nvidia-enheter till Wolf, Wolfs konfigurationsmapp, woof-network med Podman 5 (testpaket). Första skrivbordet (Wolf UI, sedan XFCE) startar i Proxmox-VM:en. |
| 2026-12-21 | Felsökning: XFCE kraschar (glycin/bwrap), laggig lokal bild (kopiering via minnet, bees). Plan för DMABuf-prov; paus till 2026-12-22. |
