# Woof – Wolf but tamed

Woof gör en vanlig dator till flera separata skrivbord: varje skärm får ett eget
[Wolf](https://github.com/games-on-whales/wolf)-skrivbord (XFCE i en container) med
egna tangentbord och möss. Samma skrivbord kan fortfarande nås via Moonlight som vanligt.

Woof är en bootc-avbildning (Fedora från Universal Blue + Nvidia) som installeras på
en USB-SSD och startar på vilken dator som helst, eller i en Proxmox-VM med eget grafikkort.

> **Status: prototyp (fas 1, del 1).** Bild och inmatning till lokala skärmar.
> Ljud, webbgränssnitt och eget nätverk per skrivbord kommer i nästa steg.
> Se [Kända begränsningar](#kända-begränsningar).

## Så fungerar det

```
 Skärm 1 (HDMI-A-1)          Skärm 2 (DP-2)
 ┌───────────────┐           ┌───────────────┐
 │  XFCE plats1  │           │  XFCE plats2  │      ◄── visas i helskärm av värdens Sway
 └───────▲───────┘           └───────▲───────┘
         │ okodade bildrutor (unixfd)│
 ┌───────┴───────────────────────────┴───────┐
 │ Wolf: en session per plats (+ Moonlight)  │
 └───────▲───────────────────────────▲───────┘
         │ Wolf-API: sessions/input  │
 ┌───────┴───────────────────────────┴───────┐
 │ woof-seatd: tar över tangentbord/möss     │
 │ (EVIOCGRAB) och skickar till rätt plats   │
 └───────────────────────────────────────────┘
```

- **Värden** har inget eget skrivbord. Sway körs osynligt och visar bara platserna.
- **Wolf** körs oförändrad som Podman Quadlet. Woof startar sessioner via Wolfs API.
- **woof-seatd** (Rust, `seatd/`) startar en session per skärm, visar den på rätt skärm
  och kopplar tangentbord och möss till rätt session. Inuti varje plats är det ett vanligt
  XFCE med flytta, ändra storlek, maximera, minimera och Alt+Tab.
- **woof-prepare** anpassar Wolf till datorns grafikkort vid varje start (Nvidia, AMD,
  Intel), så samma disk fungerar på olika datorer.

## 1. Skapa repot och första bygget

1. Skapa ett **publikt** repo `karlandreasa/woof` på GitHub och pusha den här katalogen.
2. GitHub Actions bygger avbildningen (*Build container image*) och lägger den på
   `ghcr.io/karlandreasa/woof:latest`. Första bygget tar en stund.
3. Gör paketet publikt: GitHub → din profil → *Packages* → `woof` → *Package settings* →
   *Change visibility* → *Public*. Annars kräver installation och uppdatering inloggning.
4. *Valfritt:* signering. Kör `cosign generate-key-pair`, lägg `cosign.pub` i repot och
   innehållet i `cosign.key` som hemligheten `SIGNING_SECRET`. Utan hemligheten hoppas
   signeringen över.

Diskavbildningar (qcow2 och installations-ISO) byggs med arbetsflödet
*Build disk images* (Actions → *Run workflow*) och laddas ner som artefakter.

## 2a. Installera på en USB-SSD

Från valfri Linux-dator med Podman (t.ex. Bazzite):

```bash
sudo ./install-to-ssd.sh
```

Skriptet visar vilken disk systemet är startat från, listar alla diskar och låter dig
välja. Systemdisken och monterade diskar går inte att välja, och du bekräftar genom att
skriva diskens serienummer. Mer info i början av skriptet.

Starta sedan datorn från SSD:n via startmenyn (ofta F12, F8 eller Esc).
**Secure Boot måste vara avstängt** (Nvidias moduler är inte signerade med din nyckel).

## 2b. Installera i Proxmox (med eget grafikkort)

Förutsätter att IOMMU/PCI-genomkoppling redan fungerar på Proxmox-värden.

1. Kör *Build disk images* i GitHub Actions och ladda ner `qcow2`-artefakten.
   Lägg gärna in din SSH-nyckel i `disk_config/disk.toml` först.
2. Skapa en VM:
   - *Machine*: `q35`, *BIOS*: `OVMF (UEFI)` med EFI-disk, **utan** förregistrerade
     nycklar (Secure Boot av).
   - *CPU*: `host`, minst 4 kärnor. *Minne*: minst 8 GB (mer om flera platser).
   - Ingen disk i guiden. *Display*: `none` när grafikkortet är genomkopplat.
3. Importera disken och koppla den till VM:en:
   ```bash
   qm importdisk <vmid> woof.qcow2 local-lvm
   qm set <vmid> --scsi0 local-lvm:vm-<vmid>-disk-1 --boot order=scsi0
   ```
   (Kontrollera diskens namn med `qm config <vmid>` efter importen.)
4. Koppla igenom grafikkortet: *Hardware* → *Add* → *PCI Device* → kortet,
   med *All Functions* (bild + HDMI-ljud) och *PCI-Express*.
5. Koppla igenom en hel **USB-kontroller** (som PCI-enhet) för tangentbord och möss.
   Enskilda USB-enheter fungerar också, men då upptäcks nya enheter inte automatiskt.
6. Starta VM:en. Skärmarna kopplas till grafikkortets utgångar som på en vanlig dator.

Alternativ: boota installations-ISO:n från *Build disk images* och installera som vanligt.

## 3. Första start

1. `woof-sway` loggar in värden i Sway (svart skärm).
2. `woof-prepare` hittar grafikkortet. På Nvidia byggs Wolfs drivrutinsvolym första
   gången (laddar ner Nvidias drivrutin, några minuter, kräver internet).
3. Wolf startar och hämtar sina containeravbildningar (första gången tar det en stund).
4. `woof-seatd` startar XFCE på första skärmen med alla tangentbord och möss.

Följ förloppet via SSH eller textkonsolen (Ctrl+Alt+F2):

```bash
journalctl -fu woof-prepare -u wolf -u woof-seatd
```

## 4. Fler platser

```bash
sudo woof-seatd list        # skärmar, enheter (med färdiga regler) och Wolf-appar
sudo nano /etc/woof/seats.toml
sudo systemctl restart woof-seatd
```

Varje `[[seat]]` får en skärm och de enheter som reglerna pekar ut. Regler:

| Regel | Matchar | Följer med till andra datorer |
|---|---|---|
| `usb:VVVV:PPPP[:serie]` | en viss enhet (tillverkare, modell, ev. serienummer) | ja |
| `by-id:<namn>` | namn i `/dev/input/by-id` | ja, om enheten har serienummer |
| `by-path:<namn>` | en viss USB-port eller hubb | nej, bara den här datorn |
| `name:<namn>` | enhetens namn | ja |

Jokertecken `*` och `?` fungerar. En regel går före `default = true`, som får alla
enheter som ingen regel pekar ut. Enheter som inte hör till någon plats styr ingenting.

## 5. Moonlight

Wolf fungerar som vanligt: lägg till datorn i Moonlight och öppna PIN-länken som visas
i `journalctl -u wolf`. Brandväggen är redan öppnad för Moonlights portar.

## Kända begränsningar

Det här är en prototyp som inte har körts på riktig hårdvara än. Mest troligt att
behöva justeras: JSON-formatet mot Wolfs API och visarens bildformat.

- **Inget ljud på lokala platser än.** Ljudet kastas tills ljudstyrningen är klar.
- **Hemkatalogen sparas inte mellan omstarter** för lokala platser (Wolf skapar en ny
  tillfällig klient per session). Installerade Flatpaks och inställningar försvinner när
  platsen startas om. Åtgärdas i nästa steg med en fast klient per plats.
- **Ändrad konfiguration kräver omstart** av `woof-seatd`, och då startar platserna om.
- **Handkontroller** kopplas inte till lokala platser än (bara tangentbord och möss).
- **Wolfs zero-copy är avstängt** (`WOLF_USE_ZERO_COPY=FALSE`) för att lokala skärmar ska
  få bildrutorna i vanligt minne. Det kostar lite CPU, även för Moonlight.
- **Inmatningen går via Wolfs HTTP-API**, ett anrop per händelse (musrörelser slås ihop).
  Fördröjningen behöver mätas.
- **Appen kopieras till Moonlight-profilen.** Wolfs API kan bara starta appar i
  Moonlight-profilen, så `woof-seatd` kopierar dit XFCE första gången. Den syns därför
  också i Moonlights applista.
- **Nätverk:** skrivborden delar värdens nätverk via Podmans NAT. Egen MAC och IP per
  skrivbord kommer senare.
- **En skärm per plats.** Utökat skrivbord över flera skärmar kräver ändringar i Wolf (fas 2).
- **Secure Boot** måste vara avstängt.

## Felsökning

```bash
systemctl status woof-prepare wolf woof-seatd woof-sway
journalctl -u wolf -b                 # Wolf, inkl. bildpipelines
journalctl -u woof-seatd -b           # platser, enheter
cat /run/woof/wolf.env                # valt grafikkort
RUST_LOG=debug woof-seatd list        # mer detaljer
```

## Byggt på

- [Wolf / Games on Whales](https://github.com/games-on-whales) – streaming, sessioner och appar
- [Universal Blue image-template](https://github.com/ublue-os/image-template) – bygg och
  diskavbildningar (Apache-2.0, se `LICENSE`), Nvidia via [ublue-os/akmods](https://github.com/ublue-os/akmods)
- Tangentbordstabellen i `seatd/src/keymap.rs` är härledd ur
  [inputtino](https://github.com/games-on-whales/inputtino)

---
SERVAND.se · support@servand.se
