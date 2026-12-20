# Woof – Wolf but tamed

Woof gör en vanlig dator till flera separata skrivbord: varje skärm får ett eget
[Wolf](https://github.com/games-on-whales/wolf)-skrivbord (XFCE i en container) med egna
tangentbord, möss, handkontroller och eget ljud. Samma skrivbord, och Steam Big Picture,
nås också via Moonlight. Allt styrs från ett webbgränssnitt.

Woof är en bootc-avbildning (Fedora från Universal Blue + Nvidia) som installeras på en
USB-SSD och startar på vilken dator som helst, eller i en Proxmox-VM med eget grafikkort.

> **Status: fas 1, ej provkörd på riktig hårdvara än.** Se [Kända begränsningar](#kända-begränsningar).

## Vad som ingår

- **Ett skrivbord per skärm** med vanliga fönster: flytta, ändra storlek, maximera, minimera, Alt+Tab.
- **Admin-skrivbordet** startar automatiskt på första skärmen och får alla enheter som inte
  är kopplade till någon annan plats.
- **Enheter kopplas i webbgränssnittet** utan omstart, antingen per enhet (följer med mellan
  datorer) eller per USB-port. Rör musen eller tryck på en tangent så lyser enheten.
- **Ljud** till skärmens HDMI/DP-ljud (eller valfri utgång) per plats.
- **Handkontroller** per plats (emuleras som Xbox-kontroller).
- **Hemkatalogen sparas** per plats mellan omstarter.
- **Svenska som standard** (tangentbord och språk), ändras i webbgränssnittet och gäller alla
  skrivbord, även via Moonlight.
- **Moonlight**: "Skrivbord" och "Steam Big Picture" finns färdiga. Appar läggs till och tas
  bort i webbgränssnittet.
- **Eget nätverk**: på kabel får varje skrivbord egen MAC- och IP-adress i ditt nätverk
  (LAN-spel, skrivare och mDNS fungerar), och kan prata med värden. På wifi delar
  skrivborden värdens adress (NAT).
- **Ctrl+Alt+Del** på en plats öppnar aktivitetshanteraren; två gånger inom 5 sekunder
  startar om bara den platsen.

## Så fungerar det

```
 Skärm 1 (HDMI-A-1)          Skärm 2 (DP-2)                Moonlight-klienter
 ┌───────────────┐           ┌───────────────┐             ┌───────────────┐
 │ XFCE plats1   │           │ XFCE plats2   │             │ Skrivbord /   │
 │ (admin)       │           │               │             │ Steam BP      │
 └───────▲───────┘           └───────▲───────┘             └───────▲───────┘
         │ okodade bildrutor (unixfd) + ljud (PipeWire)            │ video
 ┌───────┴───────────────────────────┴─────────────────────────────┴───────┐
 │ Wolf: en session per plats + Moonlight-sessioner                        │
 └───────▲─────────────────────────────────────────────────────────────────┘
         │ Wolfs API
 ┌───────┴─────────────────────────────────────────────────┐
 │ woof-seatd: platser, enheter (EVIOCGRAB), webbgränssnitt│
 └─────────────────────────────────────────────────────────┘
```

| Del | Vad den gör |
|---|---|
| `woof-sway` | Värdens Sway, osynlig: visar bara platserna i helskärm. |
| `woof-prepare` | Anpassar Wolf till datorns grafikkort (Nvidia/AMD/Intel) vid varje start. |
| `woof-network` | Egen IP per skrivbord på kabel, NAT på wifi. |
| `wolf` | Wolf, oförändrad, som Podman Quadlet. |
| `woof-seatd` | Rust (`seatd/`): platser, enheter, ljud, kortkommandon och webbgränssnittet. |
| `woof-xfce`, `woof-steam` | Games on Whales XFCE/Steam + språk + aktivitetshanterare + Alt+Tab i Big Picture (`apps/`). |

## 1. Bygga

Repot bygger allt i GitHub Actions vid varje push till `main`:

- *Build container image* → `ghcr.io/karlandreasa/woof` (själva systemet)
- *Build app images* → `ghcr.io/karlandreasa/woof-xfce` och `woof-steam`

**Kontrollera att alla tre paketen är publika** (GitHub → profilen → *Packages* → paketet →
*Package settings* → *Change visibility*). Avbildningar som byggs från ett publikt repo brukar
bli publika automatiskt, men annars kan varken installationen eller Wolf hämta dem.

*Valfritt:* signering. `cosign generate-key-pair`, lägg `cosign.pub` i repot och `cosign.key`
som hemligheten `SIGNING_SECRET`. Utan hemligheten hoppas signeringen över.

Diskavbildningar (qcow2 och installations-ISO) byggs med *Build disk images*
(Actions → *Run workflow*) och laddas ner som artefakter.

## 2a. Installera på en USB-SSD

Från valfri Linux-dator med Podman (t.ex. Bazzite):

```bash
sudo ./install-to-ssd.sh
```

Skriptet visar vilken disk systemet är startat från, listar diskarna och låter dig välja.
Systemdisken och monterade diskar går inte att välja, och du bekräftar med diskens
serienummer. Starta sedan datorn från SSD:n via startmenyn (ofta F12, F8 eller Esc).
**Secure Boot måste vara avstängt.**

## 2b. Installera i Proxmox (med eget grafikkort)

Förutsätter att PCI-genomkoppling (IOMMU) redan fungerar på Proxmox-värden.

1. Kör *Build disk images* och ladda ner `qcow2`-artefakten. Lägg gärna in din SSH-nyckel i
   `disk_config/disk.toml` först.
2. Skapa en VM: *Machine* `q35`, *BIOS* `OVMF (UEFI)` med EFI-disk **utan** förregistrerade
   nycklar (Secure Boot av), *CPU* `host` (minst 4 kärnor), minst 8 GB minne, ingen disk i
   guiden, *Display* `none`.
3. Importera disken:
   ```bash
   qm importdisk <vmid> woof.qcow2 local-lvm
   qm set <vmid> --scsi0 local-lvm:vm-<vmid>-disk-1 --boot order=scsi0
   ```
   (Kontrollera diskens namn med `qm config <vmid>`.)
4. *Hardware* → *Add* → *PCI Device*: grafikkortet med *All Functions* (bild + HDMI-ljud)
   och *PCI-Express*.
5. Koppla igenom en hel **USB-kontroller** (som PCI-enhet), så upptäcks tangentbord, möss
   och handkontroller som kopplas in senare.
6. Nätverk: VM:ens nätverkskort på `vmbr0` (Proxmox brygga släpper igenom skrivbordens egna
   MAC-adresser).

Alternativ: boota installations-ISO:n och installera som vanligt.

## 3. Första start

1. Skärmen är svart en stund medan Woof gör i ordning:
   - På Nvidia byggs Wolfs drivrutinsvolym (laddar ner Nvidias drivrutin, några minuter).
   - Wolf och skrivbordsavbildningarna hämtas.
   - Wolf startas om en gång för att lägga upp platsernas fasta klienter.
2. Skrivbordet dyker upp på första skärmen med alla tangentbord och möss.
3. Öppna webbgränssnittet från en annan dator: **`http://<datorns-ip>:8090/`**, användare
   `woof`. Lösenordet visas med `sudo cat /var/lib/woof/web-password` (via SSH eller en
   textkonsol, se nedan).

Följ förloppet: `journalctl -fu woof-prepare -u woof-network -u wolf -u woof-seatd`

## 4. Använda

### Fler skrivbord
*Platser* → *+ Ny plats*, välj skärm, upplösning och ljud → *Spara*. Koppla sedan
tangentbord och mus under *Enheter*. Admin-skrivbordet (radioknappen) får allt annat.

### Kortkommandon

| Var | Kortkommando | Gör |
|---|---|---|
| Lokala skrivbord | Ctrl+Alt+Del | Aktivitetshanteraren |
| Lokala skrivbord | Ctrl+Alt+Del två gånger (inom 5 s) | Starta om just den platsen |
| Lokala skrivbord | Ctrl+Alt+F2 / Ctrl+Alt+F1 | Textkonsol / tillbaka |
| XFCE | Ctrl+Shift+Esc | Aktivitetshanteraren |
| Steam Big Picture | Alt+Tab, Alt+Shift+Tab | Byt fönster |
| Steam Big Picture | Ctrl+Shift+Esc | Aktivitetshanteraren |
| Steam Big Picture | Alt+F4 | Stäng aktivt fönster |

### Moonlight
Lägg till datorn i Moonlight och öppna PIN-länken som visas i `journalctl -u wolf`.
Moonlight-apparna hanteras under *Moonlight-appar* i webbgränssnittet.

### För hand
`/etc/woof/seats.toml` (se kommentarerna i filen) och `sudo woof-seatd list` som visar
skärmar, enheter med färdiga regler, ljudutgångar och Wolf-appar.

## Kända begränsningar

Woof har inte körts på riktig hårdvara än. Mest troligt att behöva justeras: JSON-formatet
mot Wolfs API, visarens bildformat och nätverket.

- **Ljud på flera HDMI/DP-skärmar samtidigt** kräver ofta pro-audio-läget (kryssruta i
  webbgränssnittet). Då heter utgångarna "Pro 1", "Pro 2" osv. och måste väljas för hand per plats.
  Den automatiska kopplingen mellan skärm och HDMI-ljud bygger på skärmens modellnamn.
- **En skärm per plats.** Utökat skrivbord över flera skärmar kräver ändringar i Wolf (fas 2).
- **Moonlight-sessioner** får en ny MAC-adress (och därmed IP) varje gång; bara lokala platser
  har fasta.
- **Ändrat tangentbord/språk** gäller nya sessioner direkt; för de som redan körs behövs
  *Starta om Wolf*. Steams eget språk ställs in i Steam.
- **Inte med än:** webbkamera och mikrofon per plats, att ta en skärm med ett kortkommando
  (görs i webbgränssnittet), vibration i handkontroller.
- **Wolfs zero-copy är avstängt** (`WOLF_USE_ZERO_COPY=FALSE`) för att lokala skärmar ska få
  bildrutorna i vanligt minne. Det kostar lite CPU, även för Moonlight.
- **Inmatningen går via Wolfs HTTP-API**, ett anrop per händelse (musrörelser slås ihop).
- **Secure Boot** måste vara avstängt.

## Felsökning

```bash
systemctl status woof-prepare woof-network wolf woof-seatd woof-sway
journalctl -u wolf -b                 # Wolf, inkl. bild- och ljudpipelines
journalctl -u woof-seatd -b           # platser, enheter, webbgränssnitt
cat /run/woof/wolf.env /run/woof/network.env
sudo woof-seatd list
```

## Byggt på

- [Wolf / Games on Whales](https://github.com/games-on-whales) – streaming, sessioner och appar
- [Universal Blue image-template](https://github.com/ublue-os/image-template) – bygge och
  diskavbildningar (Apache-2.0, se `LICENSE`); Nvidia via [ublue-os/akmods](https://github.com/ublue-os/akmods)
- Tangentbordstabellen i `seatd/src/keymap.rs` är härledd ur
  [inputtino](https://github.com/games-on-whales/inputtino)

---
SERVAND.se · support@servand.se
