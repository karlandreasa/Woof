# Instruktioner för AI-assistenter och utvecklare

Det här är Woof – Wolf but tamed (SERVAND.se). Läs i den här ordningen innan du gör något:

1. `docs/ARBETSLOGG.md` – mål, beslut och varför, status, nästa steg.
2. `README.md` – vad Woof är och hur det installeras och används.
3. `docs/WOLF-API.md` – Wolfs API och de egenheter Woof bygger på.

## Var du börjar

Arbeta efter **"Att göra (enda listan)"** i `docs/ARBETSLOGG.md`, steg för steg i den ordning
som står där (Steg 0 först). Punkterna i ett steg görs tillsammans. Allt under Steg 0–5 är
beställt utom det som står som förslag; idéerna är inte beställda. Berätta kort för Andreas vad
du tänker göra i ett steg innan du börjar, och fråga om något i punkten är oklart. Prova det
steget rör efter varje steg (punkt 15) och bocka av i listan.

## Arbetssätt

- **Språk:** svenska i kod, kommentarer, loggmeddelanden, webbgränssnitt och dokumentation.
- **Fråga först:** när något är oklart, kom med förslag och fråga innan du ändrar kod.
  Lägg inte till egna funktioner utöver det som efterfrågats – föreslå dem i stället.
- **Publicerat material:** krediteras SERVAND.se. Inga personliga adresser.
- **Arbetsloggen:** uppdatera `docs/ARBETSLOGG.md` i slutet av varje arbetsrunda: status,
  nästa steg, nya beslut och en rad i tabellen "Rundor".
- **Var ärlig om vad som är testat.** Inget i Woof är provkört på riktig hårdvara förrän
  arbetsloggen säger det.
- Committa och pusha till `main` när Andreas bett om det; inga PR:er behövs.
- **Prova direkt på maskinen först** (Andreas beslut 2026-12-21). Med SSH som root till
  testdatorn: kopiera ändrade skript och tjänstefiler (`/usr` är upplåst med
  `bootc usr-overlay`, Quadlet i `/run/containers/systemd`), bygg woof-seatd i en container
  och kopiera binären, eller prova direkt mot Wolfs API. Starta om bara berörda tjänster.
  Ändringarna försvinner vid omstart. Testpaketet är bara reserv när något inte går att
  prova direkt; Andreas använder det inte själv. Först när det fungerar och Andreas
  godkänt: in i repot, testerna nedan, commit och push. Skriv i arbetsloggen vad som ligger
  på maskinen men inte i repot.

## Struktur

| Sökväg | Innehåll |
|---|---|
| `Containerfile`, `build_files/build.sh` | Systemavbildningen (bootc, Fedora/uBlue + Nvidia). |
| `system_files/` | Filer som kopieras till `/` i avbildningen (tjänster, Quadlet för Wolf, Sway, konfiguration). |
| `seatd/` | `woof-seatd` i Rust: platser, enheter, ljud, ström, uppdateringar, dedup, webbgränssnitt (`seatd/web/index.html`). |
| `apps/` | Avbildningarna `woof-xfce`, `woof-kde` (bygger på woof-xfce) och `woof-wolf` (Wolf med egna patchar). |
| `install-to-ssd.sh` | Installation till USB-SSD. |
| `disk_config/` | qcow2- och ISO-bygge. |
| `.github/workflows/` | Byggen: system, appar, snabbtest av seatd, diskavbildningar. |

## Bygga och testa

```bash
cd seatd
cargo fmt && cargo clippy --release && cargo test --release   # enhetstester
cargo build --release && tests/run-integration.sh            # mot låtsas-Wolf och låtsas-Sway
tests/test-testpaket.sh                                       # testpaket-skriptet mot låtsad rot
shellcheck -S warning ../system_files/usr/libexec/woof/* ../build_files/build.sh ../install-to-ssd.sh
```

Testerna behöver bara Python 3.11+ och curl (ingen GPU, ingen riktig Wolf, inget root).
Systemavbildningen byggs i GitHub Actions; den går inte att starta i en vanlig
utvecklingsmiljö utan grafikkort.

## Vår Wolf (`apps/wolf`, `woof-wolf`)

- Wolf stable (låst med digest) där bildytan (gst-wayland-display, `016b4fc`) och Wolf självt
  (C++, `WOLF_REV`) byggs om från samma källkod med patchar ur `apps/wolf/*.patch`. Varje ändring
  är en egen patchfil.
- Bygg lokalt: `podman build --build-arg JOBS=6 -f apps/wolf/Containerfile apps` (varje process kan
  ta 1 GB minne). För prov på maskinen räcker det att föra över `/wolf/wolf` och lägga det ovanpå
  avbildningen som finns där.
- Versionerna hör ihop (Wolf, bildytan och GStreamer 1.26.7); byt dem samtidigt.
- gst-interpipe (bytet av bildkälla) byggs också om, se `interpipe-storlek.patch`.
- Bygg alltid med samma `JOBS`: ett ändrat värde bygger om hela Wolf (tio minuter i stället för en).
  Kontrollera slutkoden och att ändringen finns i filen innan den provas på maskinen.
- Bildytans egna tester: `cargo test --release` i `/src/wayland-display-core` i steget `bildyta`, med
  `XDG_RUNTIME_DIR` satt till en egen mapp. Kräver inget grafikkort.
- `woof-wolf` måste vara byggd och publik på ghcr.io innan en systemavbildning som pekar på en
  ny version publiceras.

## Byggen i GitHub Actions

- **Nattbygget kan falla av yttre orsaker.** 2026-12-22 svarade inte negativo17.org; då kom
  32-bitars Mesa från Fedora i annan version än basens och krockade ("conflicts with file from
  package mesa-…"). Inget publiceras när bygget faller; kör om när förrådet svarar.

- *Build container image* (systemet) byggs vid push till `main` och varje natt, men **inte**
  när bara `*.md`, `docs/**` eller `seatd/tests/**` ändrats (`paths-ignore` i `build.yml`).
  Lägger du till nya filtyper som inte påverkar systemet: lägg till dem där också.
- *Build testpaket* körs vid ändringar i `seatd/**`, `system_files/**` och
  `build_files/make-testpaket.sh`: testar, bygger statisk woof-seatd och packar testpaketet
  (release `testpaket`, plus `seatd-dev` med bara binären för äldre system). På datorn läggs
  det in med knappen *Hämta testpaket* (skriptet `system_files/usr/libexec/woof/testpaket`,
  inbäddat i woof-seatd). Använd det för snabba provningar; en vanlig systembuild gör det
  permanent.
- *Build app images* körs vid ändringar i `apps/**` och varje måndag.
