# Woof – arbetslogg

Den här filen gör att arbetet kan tas upp igen i en ny chatt (oavsett Claude-plan) eller av
någon annan. Den uppdateras efter varje arbetsrunda.

**Fortsätta i en ny chatt:** "Läs `docs/ARBETSLOGG.md` och `README.md` i
karlandreasa/Woof och fortsätt där vi slutade."

Senast uppdaterad: 2026-12-23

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
- **Provat direkt på VM:en 2026-12-22** (provades först utanför repot; allt fördes in i repot i 84d4f00
  utom borttagningen av raop, se punkt 2):
  - `GLYCIN_DISABLE_SANDBOX=i-know-the-risks` i `locale_env()`: XFCE startar utan krasch
    (observerat några minuter).
  - Lobbyn med `video_producer_buffer_caps = "video/x-raw(memory:DMABuf)"` och visarens
    pipeline utan `videoconvert` (`interpipesrc … ! unixfdsink`). Fungerar på RTX 3060
    (`AB24:0x0300000000606010`), visas direkt av `waylandsink` i Sway.
  - **DMABuf flimrar, ersatt av CUDA:** gst-wayland-display har bara EN DMABuf-ruta
    (`output_buffer`) som ritas om varje bild, pekaren sist, medan Sway läser den → pekaren
    flimrar. På Nvidia används nu `video/x-raw(memory:CUDAMemory)` (pool av rutor):
    `interpipesrc … ! cudaipcsink ipc-mode=mmap sync=false address=<socket>` i Wolf och
    `cudaipcsrc ! queue ! cudadownload ! glimagesink sync=false` på värden. Uppmätt 120
    bilder/s i 3440×1440 i ett fristående prov. Andreas: "nu tror jag det är löst".
    AMD/Intel behöver en egen lösning (samma enda DMABuf-ruta).
  - Wolf döljer alltid pekaren efter 5 s utan rörelse (hårdkodat i `comp/rendering.rs`).
    Provat: `spawn_sender` skickar en tom musrörelse (0,0) var 3:e sekund, i upp till 3 min
    efter senaste riktiga inmatning (sedan får pekaren döljas, så att skärmsläckaren kan märka
    att ingen är där). Inte provat: skärmsläckaren, och spel som själva döljer pekaren.
  - `interpipesrc` måste börja med `listen-to=woof_vantar_{session_id}` (en källa som inte
    finns); annars kommer först bild i vanligt minne från sessionens egen compositor och
    `unixfdsink` stannar ("Expecting buffers with FD memories").
  - `sessions/add` med 320×180@10: sessionens egen, osynliga compositor kopierade annars
    varje bildruta i full upplösning till vanligt minne (1072 MB/s över PCIe, nu ~1).
  - `lobby_key` har fått `"caps"` (nu `"cuda"`) så att gamla lobbies inte återanvänds.
  - 120 Hz: `refresh = 120` i `/etc/woof/seats.toml` (ligger kvar efter omstart, kopia i
    `seats.toml.bak-60hz`) och `swaymsg output DP-3 mode 3440x1440@119.991Hz` (till omstart).
    Uppmätt 120 bilder/s. Andreas: "mycket bättre".
  - **Upplösning och Hz i webbgränssnittet:** listor med skärmens lägen (`modes` från Sway) och
    *Automatiskt* (0 i `seats.toml`: skärmens första läge = egen upplösning, högsta Hz upp till
    240). Woof ställer in skärmen på skrivbordets läge vid lokal visning. Varning innan
    skrivbord startas om eller stängs. Saknas skärmen behåller ett körande skrivbord sin
    storlek. Provat på VM:en: skärmen går från 60 till 120 Hz när woof-seatd startar.
    22 enhetstester och 27 integrationskontroller gröna; sidan inte provad i webbläsare än.
  - **Ljudet startade aldrig:** systemd 259 ger användaren `woof` sessionstypen `user-light`
    (ingen användarhanterare). Rättat med `Environment=XDG_SESSION_CLASS=user` i
    `woof-sway.service`, och `sway-session` startar PipeWire direkt. HDMI/DP-ljudet finns bara
    när skärmen är tänd, så `start_local` tänder skärmen först och väntar in utgången (4 s).
    Provat: strömmen kommer tillbaka till skärmen efter släckt/tänd. Hörbart ljud bekräftat.
  - **AirPlay-högtalare som utgångar:** Fedoras `pipewire.conf.d/50-raop.conf` gjorde Sonos m.fl.
    till standardutgång när skärmen släcktes. Automatiskt väljer aldrig `raop_*`. Filen är
    borttagen på VM:en (till omstart); beslut för avbildningen: se punkt 2 i Att göra.
  - XFCE-skärmlåset: `retro` har inget lösenord, så det går inte att låsa upp. Avstängt i
    platsens hem (`xfce4-screensaver /lock/enabled=false`). Startmenyns ikon satt till
    `org.xfce.panel.applicationsmenu` (GoW-avbildningen pekar på `xubuntu-logo` som saknas; den
    pekar även på temat `ePapirus-Dark` som saknas).
  - **Moonlight kraschade skrivbordet (09:02):** lokala sessionens `rtsp_fake_ip` var tom.
    Moonlight-klientens ström kopplades då till skärmens session. Grafikminnet var fullt efteråt
    (11,8 av 12,3 GB i Wolf). Rättat (`woof-<plats>`); med simulerad klient ligger minnet
    still på ca 0,9 GB. Att minnet fylldes av just detta är troligt, inte bevisat.
  - **Moonlight visar platserna:** ett val per plats (en plats: "Skrivbord", flera: platsnamnen)
    öppnar samma skrivbord som skärmen; woof-seatd ansluter klienten till lobbyn. Platser med PIN
    visas inte (Moonlight kan inte fråga). "Desktop (xfce)" göms i listorna. Eget skrivbord finns
    som "+ Separat skrivbord". Provat med riktig Moonlight:
    Andreas bekräftar samma skrivbord som på skärmen. Ljud hörs på båda ställena.
  - **Wolf kraschade när skrivbordet startades om (08:57):** lokala visningen stängdes före
    lobbyn (CUDA-kontexten rivs). Ny ordning: lobbyn först, vänta, sedan visningen. Stresstest:
    2 krascher av 6 förut, 0 av 6 respektive 0 av 5 nu. Wolf varnar fortfarande
    (`gst_object_unref: ref_count > 0`), så felet finns kvar i Wolfs videodel.
    09:48:00 kraschade Wolf igen när platsen sparades. **Orsak:** `gst-wayland-display` 016b4fc
    (i Wolf stable) släpper CUDA-kontexten en gång för mycket. Rättat uppströms i `72922fe`,
    som inte finns i Wolf stable. Den rättningen ensam ovanpå 016b4fc, byggd i
    `ghcr.io/games-on-whales/gstreamer:1.26.7`: 0 krascher på 10 rundor (även med gamla
    stoppordningen) och inga varningar. **Egen Wolf-avbildning** (`apps/wolf`, `woof-wolf`):
    Wolf stable låst till provad version, bara den filen utbytt. `wolf.container` pekar dit.
    Byggd lokalt och kör på VM:en, inte publicerad. **Vid första publiceringen:** avbildningen
    måste finnas och vara publik på ghcr.io innan systemavbildningen som pekar på den.
    Tas bort när Wolf stable har rättningen.
  - **Fallgropar i Wolf:** `sessions/add` hänger sig om Moonlight-listan är tom (Woof lägger dit
    en tillfällig app). Processer som Wolf startar ärver dess portar och hindrar omstart efter
    en krasch (platsappens kommando stänger dem). En lobby måste stoppas med sin gamla PIN,
    annars ligger containern kvar och blockerar nätverksadressen.
  - Startas skrivbordet om medan en Moonlight-klient är ansluten bryts klientens ström; den får
    ansluta igen. Inte löst.
  - `apps/xfce`: startikon, ikontema och avstängt skärmlås inbakat. Lagret provbyggt på VM:en,
    inte publicerat.
  - **Volym och tyst i panelen fungerade inte:** Wolf har en ljudserver för alla skrivbord och
    panelen styr dess standardutgång. `woof-xfce` startar nu en egen PipeWire
    (`apps/xfce/50-woof-ljud.sh`) med utgången "Skrivbordets ljud". Uppmätt: 50 % sänker, tyst
    ger noll. Den egna servern lägger till ca 40 ms. Vägen
    vidare till ljudkortet: se nästa punkt.
  - **Ljudet gled efter (rättat):** Andreas märkte att AirPlay tappade takten. Ljudkortets klocka
    går lite långsammare än datorns, och Wolfs lokala ljudväg (`interpipesrc` till `pulsesink`,
    `sync=false`) köade överskottet: ca 15 ms i minuten utan tak. Nu spelar en liten
    PipeWire-process per plats ljudet (`seatd/src/sound.rs`, `module-pulse-tunnel` från Wolfs
    mixer), som jämkar mjukt. Planar ut på ca 40 ms, hela vägen ca 85 ms. Ca 1 % av en kärna.
    Provat och förkastat: `sync=true` med `slave-method=resample` (tyst eller hackigt) och
    PulseAudios `module-loopback` (hackigt).
  - **Mikrofon per plats:** val i webbgränssnittet (`microphone` i `seats.toml`), "Ingen" från
    början. `seatd/src/mic.rs` skickar ljudet till skrivbordets "Mikrofon" genom ett rör i
    platsens ljudmapp; skrivbordet når aldrig värdens mikrofoner själv. Provat med
    låtsasmikrofon: ljudet kommer fram (ca 240 ms), stoppar vid urkoppling, tyst utan val.
    Inte provat med riktig mikrofon. Kräver appen Skrivbord.
  - **AirPlay 2 per plats** (`seatd/src/airplay.rs`, `airplay = true`, kryssruta i
    webbgränssnittet, av som standard): shairport-sync i platsens nätverk, ljudet till
    skrivbordets mixer som "AirPlay". Syns på nätverket som "plats1". Andreas har provat
    uppspelning: fungerar. Mottagaren spelar 80 ms tidigare för att väga upp vägen till
    ljudkortet (`OUTPUT_DELAY_MS`; Andreas: riktiga ljudkort går före Moonlight). Med 100 ms och
    den gamla ljudvägen bekräftade Andreas takten från start; 80 ms är inte kontrollerat med örat. Fast id från platsens MAC.
    Wifi (NAT) stöds inte än.
  - **Varje start av ett skrivbord tog en ny DHCP-adress i 24 h:** netavark skickar containerns
    id som Client-ID, så fast MAC hjälpte inte. Efter ca 25 starter svarade routern inte
    (troligen slut på adresser; fungerade igen efter omstart av routern). Rättat i
    `seatd/src/seatnet.rs`: en pod per plats (`woof-nat-<plats>`) håller nätverket med fast id
    och MAC. Skrivbordet ansluts med `ns:/proc/<pid>/ns/net` (`container:<id>` nekas av Podman
    när poden inte omfattar skrivbordet). Provat: samma adress efter två omstarter av
    skrivbordet och en av Wolf. Omstart av hela datorn inte provad. Svarar routern inte används
    datorns adress (inte provat). Podden och AirPlay startas via Podmans systemtjänst: startade
    direkt från woof-seatd dog de med tjänsten och skrivbordet tappade nätet. Appar utan plats (separat skrivbord, Steam) delar datorns adress.
  - **Utseende** (`apps/xfce/skrivbord`): Linux Mints mörka tema (Mint-Y-Dark), en rad nere med
    startmeny och programikoner, bakgrunden `xfce-leaves`. Ersätter Games on Whales tema, som
    tvingades på alla program med `GTK_THEME` så att GNOME-program (Software) helt saknade
    utseende. XFCE:s rena standard provades och valdes bort av Andreas. Fönstereffekterna är av:
    xfwm4 kraschar med dem. Platser som redan har `~/.config/xfce4` behåller den; på VM:en är de
    gamla undanflyttade (`xfce4.gow-2026-12-22`, `xfce4.standard-2026-12-22`).
  - **Flatpak fungerade inte:** Software försökte installera för hela systemet (nekas, och hade
    försvunnit vid omstart), `bwrap` var setuid (stöds inte längre) och Podman skrivskyddar
    `/proc`. Nu installeras program i platsens hemmapp (`90-woof.gschema.override`,
    `40-woof-flatpak.sh`). Provat: Flatpaks grundmiljö installeras och startar, Steams sida i
    Software ser rätt ut. Själva Steam är inte installerat. **Kvar:** `/dev/fuse` saknas i
    skrivborden, så filväljaren i Flatpak-program når inte alla filer.
  - **Kvar:** `woof-steam` har samma Fedora-version av `bwrap`; Steam-spel är inte provade.
    En ny plats startade om Wolf (rättat 2026-12-23). Platstabellen i
    webbgränssnittet är bredare än sin ruta.
  - **Skärmar in/ur:** woof-seatd märker det inom ca 10 s och startar, flyttar eller pausar den
    lokala visningen. Skrivbordet lever vidare i samma storlek. Provat med låtsasskärm i Sway,
    inte med riktig kabel.
  - **Värdnamn:** `DEFAULT_HOSTNAME="woof"` i `/usr/lib/os-release` (`build.sh`). Eget namn med
    `hostnamectl` går före.
  - Kontroller: 25 enhetstester, clippy och 34 integrationskontroller gröna.
  - Moonlight-upplösning: Wolf ändrar inte storlek på en lobby som körs. Plan: plats med skärm
    behåller skärmens läge (bilden skalas), plats utan skärm följer första klienten. Inte
    påbörjat.
  - Alla ändringar finns som patch utanför repot: `~/Projekt/woof-prov-2026-12-22.patch`.
  - **Fallgrop:** `run-integration.sh` tar över datorns riktiga tangentbord (EVIOCGRAB) om den
    körs med åtkomst till `/dev/input`. Kör den i en container utan `/dev/input`.
  - bees pausad (`systemctl mask --runtime`).
  - CPU (100 % = en kärna): Wolf 54–66 → 17 %, Sway 31 → 12 % (60 Hz); 5 % och 12 % i 120 Hz.
  - **Kvar att prova/lösa:** Moonlight mot en CUDA-lobby (`WOLF_USE_ZERO_COPY=FALSE` gäller
    fortfarande kodningen), reservväg när skärm och rendering sitter på olika kort, skärm in/ur, bredder som
    inte går jämnt ut (GStreamer 1.26 i Wolf och 1.28 på värden: `GstVideoMeta` kan inte
    läsas), inmatning och ljud.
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

### Steam, KDE och företräde (2026-12-22, provat på VM:en)

- **Steam ligger i skrivbordsavbildningen** (RPM Fusion). Big Picture är inte längre en egen
  avbildning: `woof-bigpicture` öppnar det ovanpå skrivbordet, så att spel med extra fönster
  fungerar. Eget val i Moonlight per plats ("<plats> – Big Picture") och en kryssruta per plats
  (vid start). `woof-steam` är borttagen. Provat till inloggningsrutan, inget spel startat så.
  Steam från Flatpak har en egen mapp: spel därifrån syns inte i det inbyggda.
- **KDE Plasma** (`apps/kde`, `woof-kde`, appen "Skrivbord KDE" per plats). Bygger på woof-xfce.
  KWin körs som Wayland i Wolfs Wayland, Xwayland bara för X11-program (Steam, spel). Två hinder:
  `kwin_wayland` har `cap_sys_nice`, som stoppar start i containern (tas bort i bygget), och
  `kwin_wayland_wrapper` kan inte skapa sin socket i Wolfs körmapp (KDE får `…/kde`).
  Bakgrundsbild från början: Path (ur plasma-workspace-wallpapers).
- **Den som spelar går före** (`priority.rs`): minst 15 % av grafikkortet (inte Xwayland) ger
  vikt 1000 mot 100 för processor och disk, i 60 s. Prov med 10 tunga processer på två platser:
  626 % mot 96 % processor. Bara Nvidia (nvidia-smi).
- **Dedup** startas av woof-seatd först efter 10 minuter utan aktivitet och utan spel, annars
  stoppad. Att den faktiskt startar vid tomgång är inte provat.
- Compositor-fliken är dold och inställningen låst. Nätverkssymbolen är borta, "Min IP-adress"
  finns i startmenyn. Ljudservern i skrivbordet väntar nu in wireplumber (gav ibland Wolfs ljud).
- Rättat: nattuppdateringen hämtade inte platsernas skrivbord, eftersom Moonlight-valen inte
  längre har någon egen avbildning.
- Mätt under spel i 3440x1440@120: grafikkortet 100 %, spelet ca 76 %, bildvägen (Wolf +
  visningen) ca 15 %.

- **Användare** per plats (`user`) och per Moonlight-klient (`[[client]]`). Tomt = platsens namn,
  så gamla hemmappar gäller. Samma användare på en plats och i Moonlight = samma skrivbord
  (Andreas beslut); samma användare på två platser nekas. En användare utan plats får ett
  skrivbord (`moonlight-<användare>`) när klienten ansluter, i klientens upplösning. Det ligger
  kvar tills det stängs i webbgränssnittet. Moonlight visar nu "Skrivbord" och "Steam Big
  Picture". Provat med simulerad klient mot riktiga Wolf (inspelad ström), inte med en riktig.
- **Väntebilden måste ligga i CUDA-minne** (`BUFFER_CAPS`): med vanligt minne bröts strömmen
  ("Internal data stream error") när Wolf bytte till ett skrivbord som redan kördes. 5 av 5 efteråt.
- **Tidszon** i inställningarna (standard Europe/Stockholm), gäller datorn och nya skrivbord.
- Byte av woof-seatd startar om visningen på skärmarna (några sekunder); skrivborden lever vidare.

## Att göra (enda listan)

Ordnad 2026-12-22 (sista gången 22:15) i steg som görs i den här ordningen. Punkter i samma steg
rör samma delar av Woof och görs tillsammans (färre omskrivningar och fel på vägen). Numren är
kvar från tidigare, så att hänvisningar stämmer. Allt under Steg 0–5 är beställt av Andreas
utom där det står förslag. Bocka av här och flytta till Status när något är klart. Prova det
steget rör (punkt 15) efter varje steg.

### Steg 0: grundprov innan något mer ändras
Så att senare fel går att skilja från gamla. Gör först `bootc status` och `bootc upgrade` (eller
*Uppdatera nu*), så att senaste systemavbildningen (84d4f00 eller nyare) är förberedd, och
starta sedan om.
14. Omstart av hela datorn med allt inbyggt i systemavbildningen. **Gjort 2026-12-22** med
    84d4f00: båda platserna fick samma IP-adresser som före omstarten, Nvidia, publicerade
    `woof-wolf`, AirPlay-mottagarna och båda skrivborden startade. **Inte provat:** bild på skärm
    och ljud via ljudkort (ingen skärm ansluten, se "Väntar på skärm och ljud").
    `mcelog` (stöder inte AMD) och `systemd-remount-fs` visas som fallerade; det senare gjorde
    det även före uppdateringen.

### Steg 1: snabba vinster
12 först, eftersom stegen nedan lägger till val per plats och gör tabellen bredare.
12. Platstabellen i webbgränssnittet är bredare än sin ruta. **Vald lösning:** tabellen kan
    rullas i sidled inom rutan.
2. **AirPlay-högtalare (t.ex. Sonos) valbara men aldrig förvalda** (Andreas beslut 2026-12-22,
   ersätter "raop bort i hela projektet"): de ska gå att välja per plats i webbgränssnittet, men
   aldrig väljas av sig själva, inte ens när ingen annan ljudutgång finns.
   - Fedoras `pipewire.conf.d/50-raop.conf` behålls i systemavbildningen (sökningen behövs för
     att högtalarna ska synas). I skrivbordsavbildningarna är den fortsatt borttagen.
   - *Automatiskt* väljer dem redan aldrig (`is_network` i `audio.rs`); lägg till ett test.
   - Spärra reservvägen: platsens ljudström (`sound.rs`) får bara spela på sin egen utgång.
     Saknas den ska det bli tyst, inte falla tillbaka på standardutgången.
   - En AirPlay-högtalare får inte bli standardutgång på värden.
   - Märk dem i listan, t.ex. "AirPlay: Vardagsrum".
   - Saknas utgången blir det tyst lokalt; ljudet i Moonlight påverkas inte.
   - Prova på VM:en med riktiga högtalare (Andreas tror att de fungerat som utgång från Fedora
     KDE) och mät fördröjningen. Woofs egna AirPlay-mottagare per plats påverkas inte.
13. AirPlay-mottagare på wifi (NAT) stöds inte. **Vald lösning:** en plats i taget kan vara
    AirPlay 2-mottagare på wifi, vald i webbgränssnittet; den använder datorns adress.

**Läge 2026-12-22:** 12, 2 och 13 är införda. Provat: 12 och valet i 13 i webbläsare; 2 på VM:en
(högtalarna är valbara, den tysta utgången `woof_tyst` är standard när inget ljudkort finns, en
ström vars utgång saknas kopplas inte om); 13 på VM:en med påtvingat NAT-läge (en mottagare,
annonserad med datorns adress genom datorns Avahi, port 7000 nås utifrån). **Inte provat:** ljud
till en riktig högtalare, uppspelning från telefon i 13, riktigt wifi.
AirPlay-högtalare sparas utan IP-adress (`raop_sink.<namn>.local`), eftersom adressen kan ändras.
Woofs egna mottagare göms i listan, annars kan en plats spela till sig själv.

### Steg 1b: användare och inloggning (beställt 2026-12-22)
24. **Användare i webbgränssnittet:** eget avsnitt för att skapa, byta namn på och ta bort
    användare inklusive alla deras filer. Platser väljer användare i en lista (ingen fritext).
    - Fast internt id per användare: namnbyte flyttar inga filer. Dagens platser blir användare
      med sina hemmappar kvar.
    - Borttagning visar storleken och kräver att namnet skrivs. Användaren får inte ha en plats.
    - Samma användare på två platser nekas, som idag.
    - Skrivbordsmiljön hör till användaren, inte till platsen eller klienten.
    - Inloggning per användare: *Sifferkod* (4–12 siffror), *Lösenord* eller *Ingen*. Sparas som
      hash. Ersätter platsens PIN. När koden sätts kan man skriva ett ord och se siffrorna.
25. **Inloggningsskärm i Moonlight** (entunn klient, olika användare vid olika tillfällen):
    Moonlight visar ett val, "Logga in", i stället för "Skrivbord" och "Steam Big Picture" (som
    dessutom båda har Games on Whales bild med texten "XFCE").
    - Välj användare, skriv kod. Körs skrivbordet redan kommer man direkt in. Annars väljer man KDE,
      XFCE eller Steam Big Picture (ovanpå XFCE); förra valet är förvalt.
    - Sifferplatta som på en telefon, med bokstäver som minneshjälp (2 ABC, 3 DEF, 4 GHI, 5 JKL,
      6 MNO, 7 PQRS, 8 TUV, 9 WXYZ), sudda och OK. Inga å, ä, ö, * eller #. Ett tryck per
      bokstav. Skrivna bokstäver räknas som sina siffror. Alla rader är lika höga.
    - Skärmtangentbord för *Lösenord*. Allt ska gå att styra med handkontroll, mus och pekskärm.
    - Fem fel ger väntetid som växer.
    - Koppla från: skrivbordet lever vidare, nästa anslutning kräver ny inloggning. *Logga ut* i
      startmenyn stänger skrivbordet. Automatisk inloggning kan väljas per klient (av från början).
    - Fysiska platser har fast användare tills vidare. Andreas vill ha samma inloggning även där,
      men senare.
    - *Prova först:* en enkel inloggningsskärm som app i Wolf, där woof-seatd ansluter klienten till
      skrivbordet efteråt (samma väg som idag från väntebilden). Kontrollera särskilt att en
      återupptagen Moonlight-session inte går förbi inloggningen.

**Gjort 2026-12-22 (24 och 25).** Så är det byggt:
- `[[user]]` i `seats.toml`: `id` (fast, hemmappen är `woof-<id>`), `name`, `app`, `login`
  (`none`/`digits`/`password`), `salt`, `hash` (PBKDF2, `seatd/src/secret.rs`). Filen är läsbar bara
  för root. Platsens `user` och klientens `user` (automatisk inloggning) är användar-id.
- **Äldre inställningar** flyttas vid första starten (`Config::migrate`): varje hemmapp som används
  blir en användare med samma id, platsens app och PIN följer med. Den gamla filen sparas som
  `seats.toml.fore-anvandare`. Klienternas gamla användarval nollställs: de får logga in.
  *Obs:* en äldre systemversion kan inte läsa den nya filen. Backas systemet ett steg måste den
  sparade filen läggas tillbaka.
- **Inloggningen:** `seatd/src/login.rs` (tjänst på `/run/woof/login/login.sock`) och
  `seatd/login/woof-login.py` (GTK 4, inbäddad i woof-seatd, körs i `woof-xfce` med namnet
  `WoofLogin_<session>`). Vem som frågar avgörs av socketens process-id → cgroup → containernamn,
  så en klient kan inte uppge fel session. Rätt kod gäller i två minuter, för ett skrivbord.
- Skrivbord som bara finns i Moonlight (`moonlight-<id>`) startas inte om av sig själva: när
  användaren loggar ut hamnar klienten på inloggningen igen. De startas inte heller efter en
  omstart av datorn, förrän någon loggar in.
- **Borttagning:** mappen byter namn till `.borttagen-…` och raderas i bakgrunden, även om
  woof-seatd startas om under tiden. Vägrar om skrivbordet fortfarande körs.
- Fallgropar: Wolfs bildyta bryr sig inte om helskärm (fönstret får sin storlek från
  `GAMESCOPE_WIDTH/HEIGHT`); avbildningens start kör `chmod` på `startup.sh`, som därför inte kan
  monteras skrivskyddad.
- **Provat** på VM:en med simulerad klient: rätt och fel kod, lösenord, KDE, XFCE, Big Picture
  (Steam startar; en ny användare får först Steams egen uppdatering), utloggning ur båda
  skrivborden, paus och ny anslutning, automatisk inloggning, borttagning medan skrivbordet körs.
  Webbsidan i Chromium. Flytten av de riktiga platserna utan att skrivborden stängdes.
- **Inte provat:** riktig Moonlight, handkontroll, pekskärm och mus på inloggningen,
  skärmtangentbordets knappar, återupptagen session i riktig Moonlight.
- **Kvar:** inloggning på fysiska platser (Andreas vill ha det, men senare).

26. **Fel i Wolf: frånkoppling från ett skrivbord skadar Wolf** (hittat och rättat 2026-12-22,
    `apps/wolf/frankoppling.patch`).
    Gäller även dagens "Skrivbord", inte bara inloggningen. När klienten pausar (kopplar från)
    skickar `PauseStreamEvent` EOS till strömmen (`streaming/streaming.cpp`), och samtidigt lämnar
    sessionen lobbyn (`sessions/lobbies.cpp`, `on_moonlight_session_over` → `leave_lobby` →
    `SwitchStreamProducerEvents`), som sätter `listen-to` på samma ström medan den rivs. Loggen
    fylls av `gst_inter_pipe_ilistener_push_buffer: assertion …`, och sedan kraschar nästa
    strömstart eller så slutar Wolf svara. Rättning: källan byts inte när strömmen är slut
    (paus/stopp), bara när klienten lämnar lobbyn men fortsätter strömma.
    Provat med simulerad klient (samma bildkedja som riktig Moonlight, två pauser per direkt
    stopp): Wolf utan rättningen gick sönder på fjärde varvet, med rättningen 48 av 48 varv utan
    fel. Inte provat med riktig Moonlight.
    Fallgrop i provet: klientens bildkedja måste börja med `cudaupload ! cudaconvertscale`, annars
    väljer bildytan ibland ett format den inte klarar ("failed to find a matching DRM format").
- **Wolf byggs nu från källkod** (`apps/wolf/Containerfile`, `WOLF_REV` = samma som BASE_IMAGE),
  så grunden till steg 3 finns. Nya ändringar i Wolf läggs som egna patchar.
- woof-seatd ger upp en plats efter fem omstarter och räknaren nollställs inte när Wolf startas om
  för hand. Vid prov: starta om woof-seatd.

27. **Wolf behöll en bildruta grafikminne per anslutning** (hittat 2026-12-22, **rättat 2026-12-23**,
    `apps/wolf/bildminne.patch`). 4 MB i 720p, 32 MB i 4K, tills Wolf startades om. Mätt med bara
    bildytan igång, utan kodare eller program, så felet låg där: Smithays renderare gör en EGL-bild
    av varje bildruta den ritar till men raderar den inte när renderaren stängs. EGL-bilder hör till
    grafikkortets gemensamma anslutning och blir därför kvar så länge något annat skrivbord körs.
    Bildytan släpper nu bilden först och låter renderaren städa. Patchen stänger också
    tangentbordsfilen som blev kvar per anslutning (uppströms rättning, 58e1cc4).
    **Provat:** 40 varv in i och ut ur ett skrivbord: 140 MB före och efter (förut +257 MB), 4K likaså,
    fyra omstarter av ett skrivbord likaså, öppna filer oförändrade, inga fel i Wolf.
    Bildrutan läcker även i senaste gst-wayland-display och Smithay; inte rapporterat dit.

28. **Fel bildstorlek vid byte av bildkälla** (hittat och **rättat 2026-12-23**, fel även utan VRR,
    `apps/wolf/interpipe-storlek.patch`). Gick en klient in i ett skrivbord med annan upplösning som
    ingen annan tittade på (ingen skärm ansluten) fick den veta den nya storleken först efter upp till
    någon sekund. Till dess var bilden felbeskuren. Vid utloggning kunde strömmen brytas, ungefär en gång
    av hundra. Felet ligger i gst-interpipe, som väntade på en omförhandling i stället för att säga till direkt.
    **Provat** med en tillfällig räknare i Wolf: före rättningen nästan varje bild fel under den första
    halvsekunden, efter den 0 fel på 16 nya sessioner och 160 snabba byten.
    Första försöket (släng bilder med fel storlek) gav frusen bild och togs bort.

29. **Platsens skärm visas fel när den inte är inkopplad** (hittat 2026-12-23; ändring skriven i
    `seatd/web/index.html`, fem fall av listan provade i gjs på VM:en, inte i webbläsare): i
    webbgränssnittet står det *Första lediga* i stället för den valda skärmen. Inställningen i filen är
    oförändrad och sparas rätt så länge man inte rör rutan. Ljud och mikrofon visar redan "(finns inte
    just nu)"; samma sak behövs för skärmen.

31. **Stoppade skrivbordscontainrar blir kvar när Wolf startas om: rättat 2026-12-23**
    (`wolf.container`, godkänt av Andreas). Stoppade `WoofSeat-…` och `WoofLogin_…` tas bort innan
    Wolf startar. Körande containrar rörs inte.
    - **Provat på VM:en** med en omstart av Wolf och två provcontainrar: rätt en togs bort, den andra
      var kvar, båda skrivborden startade igen.
    - *Kvar:* KDE stängdes några sekunder efter att Wolf startat om, så den containern tas först nästa
      gång. Det blir alltså några få kvar, men de samlas inte på hög.
    - *Trolig orsak* (läst i Wolfs kod, inte provat): vid avstängning väntar Wolf på att listan över
      skrivbord är tom, inte på att containrarna är borttagna (`wolf.cpp`, `runners/docker.cpp`).
      Efter en krasch städas de inte alls. Namnet innehåller skrivbordets id, så de återanvänds aldrig.
    - *Granskat på VM:en 2026-12-23:* 50 stoppade containrar. Alla har hemmappen monterad utanför
      containern. 48 innehåller bara startfiler, cache och tillfälliga filer. En har dessutom avbrutna
      hämtningar från Software (Flatpak-delar och 486 rpm-paket, ca 6 GB), en har Mint-temana, som nu
      ligger i avbildningen. Alla 50 borttagna efter Andreas godkännande; Steam och spel i hemmapparna
      oförändrade.
    - Program som installeras med dnf inne i ett skrivbord hamnar utanför hemmappen och följer aldrig
      med till nästa start, med eller utan rensning.
    - Platsernas nätverk (`woof-nat-<plats>`) är också containrar och får inte rensas.

### Steg 2: VRR (Wolfs bildyta, patch i `woof-wolf`)
Viktigast av Andreas önskemål och billigast att bygga: bildytan patchas på samma sätt som
CUDA-rättningen, utan att hela Wolf byggs om. Kan provas direkt på VM:en (RTX 3060, 120 Hz-skärm).
22. **Variabel uppdateringsfrekvens (VRR), lokalt och via Moonlight** (beställt 2026-12-22,
    viktigt för Andreas; utredning nedan):
    - *Hindret:* Wolfs bildyta (gst-wayland-display, `comp/mod.rs`, `Command::Buffer`)
      renderar en ny bild för varje begäran, tidigast en bildtid efter förra (`frame_interval`
      av lobbyns fps), även utan ny skada (`damage`). Spelens frame callbacks skickas bara då.
      Resultat: fast takt = platsens Hz, upprepade bilder när spelet är långsammare. Samma i
      Wolf stable (016b4fc) och i senaste main.
    - *Ändring som behövs (i `woof-wolf`):* vid begäran utan ny skada vänta på nästa commit från
      ett fönster (eller pekarrörelse), men högst t.ex. 1/30 s (upprepa då bilden så att
      strömmen inte svälter) och tidigast en bildtid vid maxtakten. Tidsstämplarna är redan
      verkliga (`do_timestamp`), så nedströms klarar variabel takt.
    - *Moonlight:* hårdvarukodarna (nvcodec, va, qsv, vulkan) har ingen `videorate`, bara
      mjukvarukodarna (x264/x265) tvingar fast takt. Wolfs video-RTP har tidsstämpel 0, så
      klienten visar bilder när de kommer (med V-Sync/frame pacing av i Moonlight följer en
      VRR-skärm med). Ev. förbättring: riktiga RTP-tidsstämplar.
    - *Lokalt:* Woofs visning visar redan varje bild direkt (`sync=false`); behövs
      `adaptive_sync on` för skärmen i Sway (val i webbgränssnittet).
    - Inget arbete om VRR hittat uppströms (Wolf, gst-wayland-display).
    - KDE eller XFCE spelar ingen roll: skrivbordet kör inuti Wolfs bildyta, som sätter takten.
    - *Plan:* (1) ändringen i bildytan som en patch i `apps/wolf` (samma sätt som
      `cuda-kontext.patch`, ingen ombyggnad av hela Wolf); (2) val per skärm/plats i
      webbgränssnittet som sätter `adaptive_sync on` i Sway; (3) mät bildtider lokalt (spel med
      fps under skärmens maxtakt) och via Moonlight på PC med V-Sync/frame pacing av.
    - Kräver skärm med FreeSync/G-Sync Compatible. Andreas skärm: 3440×1440, 120 Hz (DP-3).

**Kodat och mätt 2026-12-23 (22), inte provat på skärm.**
- **Bildytan** (`apps/wolf/vrr-bildyta.patch`): egenskapen `variable-refresh-rate`. En begärd bild hålls
  tills ett fönster har ritat något nytt, tidigast en bildtid vid maxtakten och senast efter 1/30 s
  (då upprepas bilden). Rörelser med dold eller låst muspekare räknas inte, annars skulle musen
  styra takten i spel. Med synlig pekare ger musrörelser nya bilder, som på en vanlig dator.
  Har ett eget test bland bildytans tester.
- **Wolf** (`apps/wolf/vrr-wolf.patch`): valfritt fält `video_settings.variable_refresh_rate` när ett skrivbord
  skapas.
- **woof-seatd:** kryssrutan *VRR* per plats (`vrr` i `seats.toml`, av från början). Skickar fältet till
  Wolf och slår på `adaptive_sync` för skärmen i Sway. Ändras valet startas skrivbordet om.
- Mätt på VM:en, tak 120 Hz, program som ritar i fast takt, genom hela kedjan till HEVC-ström:

  | Program | XFCE utan VRR | XFCE med VRR | KDE med VRR |
  |---|---|---|---|
  | 47 bilder/s | 120,0 | 47,3 | 47,0 |
  | 90 bilder/s | 120,0 | 90,0 | 89,0 |
  | `glxgears` utan tak | – | 119,6 | – |
  | inget som rör sig | 120,0 | 30,0 | 30,0 |

- **Inte provat:** VRR på en riktig skärm (`adaptive_sync`), riktiga spel, riktig Moonlight.
- Skrivbord som bara finns i Moonlight (användare utan plats) har inget eget val ännu, VRR är av där.
- Kodaren delar troligen upp bithastigheten efter full takt, så 60 bilder/s med taket 120 kan ge ungefär
  halva den valda bithastigheten. Inte mätt med krävande bild; kontrollera med ett spel.
- Fallgrop vid prov: XFCE släcker bilden efter fem minuter utan inmatning, och då syns inget program.

### Steg 3: Wolf byggd från källkod (`woof-wolf`)
Punkt 9 kräver ett nytt API-anrop i Wolf (C++), och troligen även 1. Då byggs hela Wolf från
källkod i `apps/wolf` (låst till samma version som idag) – en ombyggnad och provomgång. 9 rör
samma del av bildytan som VRR (läge och takt), så kontrollera att VRR fungerar efter 9. 8 provas
här eftersom båda ändringarna påverkar när skrivbord startas om. 23 sist och bara om tid finns.
1. **Ny plats utan att starta om Wolf: klart 2026-12-23.** Wolf kunde redan lägga till en klient
   medan den kör, men bara efter parning med PIN. Vår Wolf har nu anropet `POST /api/v1/clients/add`
   (`apps/wolf/platsklient.patch`), och woof-seatd använder det för platsens fasta klient. Saknar Wolf
   anropet skrivs klienten i `config.toml` och Wolf startas om, som förut.
   **Provat på VM:en:** en tredje plats lades till medan två skrivbord kördes. Skrivbordet startade på
   ungefär 2 s och gick att strömma; Wolf och de andra skrivborden kördes vidare i samma containrar, även
   när platsen togs bort. Provat med simulerad klient och utan skärm på den nya platsen.
9. **Moonlight-upplösning: klart 2026-12-23.** Ett skrivbord som körs byter upplösning och Hz utan att
   startas om, till det klienten begär. Val per plats i webbgränssnittet, `moonlight_resize` i
   `seats.toml`: *utan skärm* (bara när ingen skärm är ansluten, standard) /
   *alltid* / *aldrig*. Är flera klienter
   anslutna bestämmer den som kom sist. När klienten går får skärmen tillbaka sin storlek; finns ingen
   skärm ligger storleken kvar till nästa klient. Skrivbord utan plats följer alltid klienten.
   Ansluter klienten via inloggningen ändras storleken före anslutningen, annars inom 5 s.
   - *Wolf* (`storlek-wolf.patch`): `POST /api/v1/lobbies/resize`.
   - *Bildytan* (`storlek-bildyta.patch`): skrivbordet får veta den nya storleken. Förut fick det "välj
     själv" och låg kvar i den gamla. Har ett eget test.
   - *Lokal visning:* visaren dog vid storleksbyte när en klient var ansluten, eftersom GStreamer då
     valde bildpunktsförhållandet 1/2147483647. Wolf anger nu alltid 1/1.
   - **Provat på VM:en** med simulerad klient: XFCE och KDE i sex storlekar (720p till 4K, 3440×1440 och
     stående 1170×2532), 60 byten i rad utan minnesökning, VRR efter byte (47 bilder/s ger 47,0), och
     lokal visning på en låtsasskärm i Sway med *alltid*.
   - **Inte provat:** riktig Moonlight, riktig skärm, spel i helskärm under ett byte.
8. **Skrivbord som startas om medan en Moonlight-klient är inne: provat 2026-12-23, inget att rätta.**
   Klientens ström bryts inte längre. Med automatisk inloggning är klienten inne i det nya skrivbordet
   efter ungefär 5 s, i samma anslutning. Annars hamnar den på inloggningssidan. En ny anslutning går
   in direkt, även strax efter omstarten. Provat med simulerad klient; prova med riktig Moonlight.
23. **Riktiga tidsstämplar i Moonlight-strömmen: klart 2026-12-23, av från början.** Wolf skickade
    alltid 0, och då gissar Moonlight bildens tid efter när den kom fram (`VideoDepacketizer.c`), så att
    ryck i nätet blir ryck i bilden. Kryssruta under *Nätverk och Wolf*, `real_timestamps` i
    `seats.toml`; startar om Wolf och alla skrivbord.
    - *Wolf* (`tidsstampel.patch`): inställningen `real_timestamps` i `rtpmoonlightpay_video`.
    - woof-seatd skriver den i `gstreamer.video.default_sink` i Wolfs `config.toml`, men bara om Wolf har
      inställningen; annars skulle ingen Moonlight-ström starta.
    - **Mätt på VM:en** i nätverkspaketen: samma stämpel i alla paket för en bild, aldrig bakåt när klienten
      går in i ett skrivbord, 0,2 ms avdrift på 5,5 s, följer VRR (47 bilder/s ger 21,3 ms).
    - **Inte provat:** om bilden blir jämnare i en riktig Moonlight. Avgör sedan om den ska vara på från
      början. Stämpeln börjar om efter 13 timmars ström (32 bitar i 90 kHz).

### Steg 4: enheter in i skrivborden (klart i kod 2026-12-23)
7c. **Lokala handkontroller direkt in i skrivbordet: klart 2026-12-23** (Andreas val, alternativ a).
    `seatd/src/pad.rs`: kontrollens alla enheter (`event`, `js`, `hidraw`) och deras udev-uppgifter läggs in
    i platsens container med `podman exec` och `fake-udev`, som Wolf gör med sina virtuella kontroller.
    woof-seatd läser bara med (för skärmsläckning och "identifiera") och tar inte över kontrollen.
    Den gamla översättningen till en virtuell Xbox-kontroll är borttagen.
    - **Provat på VM:en** med låtsade USB-kontroller (DualSense via `uhid`, Xbox One via `uinput`) och
      SDL3 som lyssnare i skrivbordet: riktigt namn, gyro, pekyta, lampa, knappar och vibration;
      inne på 1–2 s; kommer tillbaka när skrivbordet startas om (4–5 s) och när woof-seatd startas om;
      flytt till annan plats (4–7 s); urdragning; samtidigt med en kontroll via Moonlight, var och en
      med sin egen vibration. Den andra platsen ser aldrig kontrollen.
    - Styrplattor är avstängda i värdens Sway, annars flyttar DualSense-pekytan muspekaren på skärmen.
    - **Inte provat:** riktiga kontroller (USB, Bluetooth, Xbox-dongel) och Steam.
    - **Vid flytt** av en inkopplad kontroll får spelet på den gamla platsen veta att den dragits ur. Ett
      program som struntar i det kan läsa den tills det avslutas.
    - **Steam Input och `/dev/uinput`:** Steam Input kan bara göra om en kontroll till en virtuell Xbox-kontroll om
      containern får `/dev/uinput`. Det ger program i skrivbordet möjlighet att skapa tangentbord och
      möss på värden, så det är inte påslaget. Prova först vad Steam klarar utan.
      **Beslut 2026-12-23:** `/dev/uinput` förblir av.
11. **`/dev/fuse` i skrivborden: klart 2026-12-23.** woof-seatd lägger till enheten i skrivbordens
    container, så att dokumentportalen startar. Ingen ändrad säkerhetsprofil behövdes. Provat på VM:en
    i XFCE och KDE med en tillfällig användare och Flatpak-programmet Textredigerare: det når inte en
    fil i hemmappen direkt, men via portalen, och ändringen hamnar i rätt fil. Skrivbord som redan
    körs får det efter en omstart. **Inte provat:** att klicka i själva filväljaren.
7b. **Vibration via Moonlight: provat 2026-12-23, fungerade redan.** Provat med en skärmlös klient
    byggd av `moonlight-common-c` (samma protokollkod som i de riktiga klienterna): vibration som ett
    program i skrivbordet startar når klienten för Xbox-, PlayStation- och Nintendo-kontroller, både
    när kontrollen kopplas in före och efter att man gått in i skrivbordet. Urkoppling fungerar.
    Prova med en riktig kontroll.
30. **2 s svart bild vid varje Moonlight-anslutning: rättat 2026-12-23** (`forsta-bilden.patch`, hittat vid
    provet av 7b). Wolf numrerade bilderna från 0 men Moonlight räknar från 1 och kastade den första
    hela bilden; nästa kom först efter 120 bilder. Mätt med samma klient vid 60 Hz: första
    användbara bilden efter 0,07 s i stället för 2,1 s. Felet finns i Wolf uppströms och kan skickas dit.

### Steg 5: grafikkort och bildväg (störst; hybriddelen kräver Andreas laptop)
10 och 3 skriver båda om visningen; 4 och 7 är samma val från två håll; 5 ligger i samma
inställningar; 6 behövs för att välja kort och varna. 16 visas där drivrutin och kort ändå visas.
10. **Bredder som inte går jämnt ut: finns inte längre på Nvidia** (provat 2026-12-23). Felet hörde till den
    gamla bildvägen (`unixfdsink`), som ersattes av CUDA. Prov med låtsasskärm i 1234×700, 1366×768,
    1680×1050 och 1918×1078: rätt storlek i strömmen; 1234 och 1366 är granskade för ögat och hela.
    **Beslut 2026-12-23: hoppas över.** Visningen byggs inte om till en container nu; det
    ändrar den lokala bilden utan nytta. Ta upp det igen om en ny Fedora-version får cudaipc att sluta
    fungera, eller när AMD/Intel-vägen (3) byggs. Kontrollera då VRR (22).
3. **Hybriddatorer** (Intel + Nvidia, AMD + Nvidia, valfri kombination) och datorer med bara
   Intel. Bilden ska gå direkt mellan grafikkorten när det behövs, utan extra kopior i RAM.
   Hör ihop med: lokal bild på AMD/Intel (DMABuf-vägen har bara en ruta och flimrar; CUDA
   finns bara på Nvidia) och reservväg när skärm och rendering sitter på olika kort.
   **Pågår: prov på Andreas laptop** (Intel + RTX 4060, Woof på USB-SSD, Bazzite på laptopen).
   - *Läge 2026-12-23:* första starten stannade vid `grub>` med nya rader som rullade. Senare startade
     den; orsaken är inte känd. Därefter svart skärm med muspekare, så Sway visar bild. Skrivbordet har
     inte synts än. Okänt om laptopen hade internet: första starten hämtar flera GB, och Woof har inget
     sätt att välja wifi. Root har inget lösenord, så det går inte att logga in i textkonsolen.
   - *Nästa steg, från Claude Code i Bazzite med SSD:n inkopplad (inte provat):*
     1. Undersök SSD:n skrivskyddat först: `lsblk -f`, EFI-partitionen, `grub.cfg`, `bootuuid.cfg`,
        `loader/entries` och om UUID:erna stämmer. Läs journalen från starten (`journalctl -D` mot
        SSD:ns `var/log/journal`): nätverk, `woof-prepare`, `woof-network`, `wolf`, `woof-seatd`.
     2. Visa Andreas vad som ska ändras innan något skrivs. Bara SSD:n ändras, inte Bazzite.
     3. Wifi: kopiera Bazzites sparade anslutning till SSD:ns `etc/NetworkManager/system-connections`
        (ägare root, rättighet 600).
     4. Tailscale: finns inte i Woof. Förslag: container via Quadlet i `/etc/containers/systemd` med
        tillståndet i `/var`, så att det överlever uppdateringar. Andreas loggar in själv.
     5. SSH-nyckel för root från Bazzite, så att Woof kan felsökas när laptopen startat från SSD:n.
     6. Filer som skrivs från Bazzite behöver rätt SELinux-märkning, annars nekas de i Woof.
     - Systemets `/etc` ligger på SSD:n under `ostree/deploy/default/deploy/<id>.0/etc` och `/var` under
       `ostree/deploy/default/var`. Lösenord, nycklar och adresser ska aldrig in i repot.
   - *Prova sedan utan ändringar i bildvägen.* Enligt koden ritas skrivbordet på Nvidia-kortet och
     visaren kopierar bilden via RAM (`cudadownload`) till det kort Sway använder. Mät det först
     (inbyggd skärm, sedan extern), och föreslå därefter hur bilden kan gå direkt mellan korten.
   - *Kontrollera också:* laptopens pekplatta är troligen död, eftersom `sway.config` stänger av alla
     `type:touchpad` (gjort för DualSense).
   - **Förslag, inte godkända:** välja wifi i Woof, och Tailscale inbyggt.
4. **Grafikkort per plats**, oberoende av fysisk skärm. Lägen: Automatiskt / visst kort /
   Ingen styrning. Sätter lobbyns `wayland_render_node`/`runner_render_node` och
   PRIME-variabler (`__NV_PRIME_RENDER_OFFLOAD`, `__GLX_VENDOR_LIBRARY_NAME`,
   `__VK_LAYER_NV_optimus`, `DRI_PRIME`/`MESA_VK_DEVICE_SELECT`) i runnern.
7. Ev. välja Sways huvudkort (`WLR_DRM_DEVICES`) automatiskt efter var skärmarna sitter.
5. **Val av kodningskort för Moonlight** (`WOLF_ENCODER_NODE`), t.ex. Intel QuickSync.
6. **Visa VRAM/RAM-användning och varna: klart 2026-12-23** (`seatd/src/memory.rs`). Raden under *Just nu*,
   läses var 5:e sekund. Varning överst på sidan och i händelserna från 90 %, borta igen under 85 %.
   Nvidia via `nvidia-smi`, AMD via `mem_info_vram_*`; Intel har inget eget minne att visa. Ett sovande
   grafikkort väcks inte. Provat på VM:en (RTX 3060) och varningen med påhittade siffror i webbläsaren;
   AMD bara i enhetstest.
16. **Förslag, inte godkänt:** varning i webbgränssnittet om Secure Boot är på (Nvidia-drivrutinen laddas då inte och
    Sway kör på firmware-bildbufferten, "Unknown"-skärm).

### Provning efter varje steg
15. Steam-spel från start till slut; att dedup verkligen startar vid tomgång; riktig mikrofon;
    riktig skärmkabel in/ur; Moonlight med riktig klient för användare utan plats; att
    Moonlight släpps in direkt efter att skrivbordet startats om; reserven
    när routern inte svarar på DHCP; skärmsläckaren och spel som själva döljer pekaren.

### Väntar på skärm och ljud (Andreas, om några dagar)
- Handkontroller (7c, 7b): riktig kontroll i USB och Bluetooth, i spel och i Steam; vibration även via Moonlight.
- Riktiga tidsstämplar (23): samma spel i Moonlight över wifi med kryssrutan av och på; är rörelserna jämnare?
- Moonlight-klient med annan upplösning mot en plats med skärm, valet *alltid* (9): bilden på skärmen ska
  skalas medan klienten är ansluten och sedan bli som förut.
- Bild på skärmen och hörbart ljud via HDMI/DP efter omstart med 84d4f00.
- Punkt 2: dra ur skärmen medan ljud spelas: tyst lokalt, inget ljud i någon AirPlay-högtalare,
  Moonlight-ljudet fortsätter. Kommer skärmen tillbaka ska ljudet göra det.
- Punkt 13 på en dator med riktigt wifi.
- VRR (22): slå på *VRR* för platsen, spela något som ligger under 120 bilder/s och se på skärmens egen
  Hz-visning att takten följer med. Sedan samma sak i Moonlight med V-Sync och frame pacing av.
- Inloggningen (24): riktig Moonlight, handkontroll, pekskärm och mus på knapparna.

### Idéer (inte beställda)
17. Grafikläge för MUX (envycontrol/supergfxctl), "gäller efter omstart". **Pausad** (Andreas
    kör alltid hybridläge; punkt 3 ska fungera bra i hybridläge).
18. Utökat skrivbord över flera skärmar för en plats (kräver ändringar i Wolf: flera
    utgångar i gst-wayland-display, en ström per utgång) – "fas 2".
19. Ta en skärm med kortkommando (t.ex. Super+Ctrl+siffra).
20. Webbkamera per plats.
21. Frysa oanvända platser (`podman pause`).

### Gjort från tidigare listor

- Värdnamn `woof`, AirPlay 2 per plats, upplösning/Hz från skärmen, skärmbevakning och
  borttagen supportadress: klart 2026-12-22 (se Status).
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
- Rättat direkt: *Starta om skrivbordet* var gråad just när platsen stoppats efter fel.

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
| 2026-12-22 | Prov direkt på VM:en: glycin-rättelsen, bilden kvar på grafikkortet hela vägen (DMABuf, sedan CUDA), minimal sessionscompositor, 120 Hz, synlig pekare, val av upplösning/Hz i webbgränssnittet, platserna direkt i Moonlight, två Wolf-krascher, egen ljudserver och AirPlay per plats, DHCP-felet hittat. |
| 2026-12-22 | Steam i skrivbordet med Big Picture ovanpå, KDE som val, företräde för den som spelar, dedup bara vid tomgång. |
| 2026-12-22 | Användare per plats och Moonlight-klient, tidszon. Allt från dagens prov på VM:en inlagt i repot, byggen startade. |
| 2026-12-22 | Att-göra samlat i en lista; nytt: ny plats utan omstart av Wolf, raop bort i hela projektet. |
| 2026-12-22 | Lösningar valda för kända fel 8–13 (8: återanslutning räcker, 9: storleksbyte i Wolf med val per plats, 10: visning med Wolfs GStreamer, 11: /dev/fuse, 12: rullning, 13: en AirPlay-plats på wifi). |
| 2026-12-22 | Beställt: vibration via Moonlight (7b) och lokala handkontroller direkt in i skrivbordet (7c). |
| 2026-12-22 | Att-göra-listan ordnad i steg (grundprov, snabba vinster, Wolf, enheter, grafikkort). Paus: Andreas har inte tillgång till datorn. |
| 2026-12-22 | VRR utredd (Wolfs bildyta renderar i fast takt; ändring i woof-wolf behövs), lagd som idé 22. |
| 2026-12-22 | Beställt i steg 2: valbara riktiga tidsstämplar i Moonlight-strömmen (23). |
| 2026-12-22 | Listan omordnad: VRR beställd som eget steg 2 (patch i bildytan), Wolf från källkod steg 3 med tidsstämplar sist (låg prioritet). |
| 2026-12-22 | Punkt 2 ändrad: AirPlay-högtalare ska vara valbara i webbgränssnittet men aldrig förvalda (inte infört i koden än). |
| 2026-12-22 | Steg 0 gjort (omstart med 84d4f00). Steg 1 infört (12, 2, 13), ljud och riktigt wifi återstår att prova. Beställt: användare och inloggningsskärm i Moonlight (steg 1b, 24 och 25). |
| 2026-12-22 | Inloggningsskärmen provad med simulerad klient: fungerar. Fel i Wolf vid frånkoppling från ett skrivbord hittat och avgränsat (26). |
| 2026-12-22 | Wolf byggs från källkod; felet vid frånkoppling rättat (26), 48 av 48 varv utan fel. |
| 2026-12-22 | Användare i webbgränssnittet och inloggning i Moonlight (24, 25). Provat med simulerad klient på VM:en. |
| 2026-12-23 | Wolfs grafikminne växte med en bildruta per anslutning (27): rättat i bildytan, 40 av 40 varv oförändrat minne. |
| 2026-12-23 | VRR (22) kodat och mätt med simulerad klient, av från början; provas på skärm senare. Fel bildstorlek vid byte av bildkälla rättat (28). Ny plats utan omstart av Wolf (1). |
| 2026-12-23 | Skrivbord som körs följer Moonlight-klientens upplösning (9), val per plats. Provat med simulerad klient och låtsasskärm. |
| 2026-12-23 | Riktiga tidsstämplar i Moonlight (23), av från början. Omstart av skrivbord under en klient provad (8). Steg 3 klart i kod. |
| 2026-12-23 | Lokala handkontroller direkt in i skrivbordet (7c). `/dev/fuse` i skrivborden (11). Vibration via Moonlight provad (7b). Rättat 2 s svart bild vid anslutning (30). |
| 2026-12-23 | Minnesanvändning och varning i webbgränssnittet (6). Udda bredder provade, felet finns inte kvar (10). |
| 2026-12-23 | Beslut: 10 hoppas över, `/dev/uinput` förblir av. Ändring för 29 skriven och listan provad i gjs. Kvarblivna containrar (31) granskade och borttagna, rensning när Wolf startar provad på VM:en. |
| 2026-12-23 | Laptop-provet (3) påbörjat: startar från USB-SSD till svart skärm med pekare. Fortsätter från Claude Code i Bazzite. |
