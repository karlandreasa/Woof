# Woof – Wolf but tamed

Woof gör en vanlig dator till flera separata skrivbord: varje skärm får ett eget
[Wolf](https://github.com/games-on-whales/wolf)-skrivbord (XFCE i en container) med egna
tangentbord, möss, handkontroller och eget ljud. Varje skrivbord kan visas lokalt, via
Moonlight eller båda samtidigt. Allt styrs från ett webbgränssnitt.

Woof är en bootc-avbildning (Fedora från Universal Blue + Nvidia) som installeras på en
USB-SSD och startar på vilken dator som helst, eller i en Proxmox-VM med eget grafikkort.

> **Status: fas 1, ej provkörd på riktig hårdvara än.** Se [Kända begränsningar](#kända-begränsningar).
> Beslut, status och nästa steg finns i [docs/ARBETSLOGG.md](docs/ARBETSLOGG.md).
> Utvecklare och AI-assistenter: läs [AGENTS.md](AGENTS.md); Wolfs API beskrivs i [docs/WOLF-API.md](docs/WOLF-API.md).

## Vad som ingår

- **Ett skrivbord per plats** med vanliga fönster: flytta, ändra storlek, maximera, minimera, Alt+Tab.
- **Lokalt, via Moonlight eller båda.** Skrivbordet körs alltid; den lokala skärmen kan slås
  av och på i farten utan att skrivbordet stängs, och Moonlight-klienter kan hoppa in i samma
  skrivbord (och kopplas från i webbgränssnittet).
- **Utan skärm**: platser som saknar skärm körs ändå och nås via Moonlight. Datorn kan alltså
  startas helt utan skärm.
- **Admin-skrivbordet** startar på första skärmen och får alla enheter som inte är kopplade
  till någon annan plats.
- **Enheter kopplas i webbgränssnittet** utan omstart, per enhet (följer med mellan datorer)
  eller per USB-port. Rör musen eller tryck på en tangent så lyser enheten.
- **Ljud** till skärmens HDMI/DP-ljud (eller valfri utgång) per plats.
- **VRR** (variabel uppdateringsfrekvens) per plats: bilden följer spelets takt, både på en
  FreeSync/G-Sync Compatible-skärm och i Moonlight. Av från början.
- **Handkontroller** per plats: spel och Steam ser den riktiga kontrollen, med vibration, gyro, pekyta
  och lampor. Även handkontroller via Moonlight vibrerar.
- **Användare** med egna filer, eget Steam och eget skrivbord. Logga in som vem som helst från en
  Moonlight-klient, med sifferkod, lösenord eller ingetdera. Samma användare på en plats och i
  Moonlight ger samma skrivbord.
- **XFCE eller KDE Plasma** per användare, med Steam inbyggt i båda. Byt när du vill, filer och spel följer med.
- **AirPlay-mottagare** per plats (på wifi en plats i taget) och valbar mikrofon.
- **AirPlay-högtalare** (t.ex. Sonos) kan väljas som platsens ljudutgång, men väljs aldrig automatiskt.
- **Den som spelar går före** i processor och disk (Nvidia).
- **Svenska som standard** (tangentbord och språk), gäller alla skrivbord.
- **Moonlight**: parning med PIN i webbgränssnittet; "Logga in" leder till användarens
  skrivbord (KDE, XFCE eller Steam Big Picture); fler appar läggs till och tas bort i webbgränssnittet.
- **Eget nätverk**: på kabel får varje skrivbord egen MAC- och IP-adress (LAN-spel, skrivare,
  mDNS) och kan prata med värden. På wifi delar skrivborden värdens adress (NAT).
- **Ström**: skärmen släcks efter en stunds inaktivitet och tänds vid inmatning; valbart
  viloläge när ingen använder datorn; Wake-on-LAN.
- **Uppdateringar** av system, Woof, Wolf och skrivbord, automatiskt nattetid (bara när ingen
  använder datorn) eller med knappar i webbgränssnittet.
- **Dedup och komprimering** (btrfs + bees): samma spel på flera platser tar plats en gång.
  Körs bara när ingen använder datorn.
- **Ctrl+Alt+Del** öppnar aktivitetshanteraren; två gånger inom 5 s startar om bara den platsen.

## Så fungerar det

```
 Skärm 1                 Skärm 2                         Moonlight-klienter
 ┌──────────────┐        ┌──────────────┐              ┌──────────────────────┐
 │ lokal visning│        │ lokal visning│              │ Skrivbord/Big Picture│
 └──────▲───────┘        └──────▲───────┘              └──────────▲───────────┘
        │ okodad bild (unixfd)  │                                 │ video
 ┌──────┴───────────────────────┴─────────────────────────────────┴───────────┐
 │ Wolf: en lobby per plats (skrivbordet), sessioner ansluter till lobbyn      │
 └──────▲─────────────────────────────────────────────────────────────────────┘
        │ Wolfs API
 ┌──────┴──────────────────────────────────────────────────────────┐
 │ woof-seatd: platser, enheter (EVIOCGRAB), ström, uppdateringar, │
 │ webbgränssnitt                                                   │
 └─────────────────────────────────────────────────────────────────┘
```

Varje plats är en Wolf-**lobby**, ett skrivbord som körs oavsett vem som tittar. Den lokala
skärmen är en Wolf-session som ansluts till lobbyn, precis som en Moonlight-klient. Därför
kan lokal visning slås av och på medan skrivbordet lever vidare, och woof-seatd kan startas
om utan att skrivborden stängs.

| Del | Vad den gör |
|---|---|
| `woof-sway` | Värdens Sway, osynlig: visar bara platserna i helskärm. |
| `woof-prepare` | Anpassar Wolf till datorns grafikkort (Nvidia/AMD/Intel) vid varje start. |
| `woof-network` | Egen IP per skrivbord på kabel, NAT på wifi, Wake-on-LAN. |
| `wolf` | Wolf som Podman Quadlet: `woof-wolf`, Wolf stable med en rättning av bilddelen (`apps/wolf`). |
| `woof-seatd` | Rust (`seatd/`): platser, enheter, ljud, ström, uppdateringar, dedup och webbgränssnittet. |
| `woof-xfce`, `woof-kde` | Skrivborden (`apps/`): Games on Whales XFCE + språk, Steam, eget ljud och utseende. KDE bygger på `woof-xfce`. |

## 1. Bygga

GitHub Actions bygger allt vid push till `main`:

| Arbetsflöde | Bygger | Tid |
|---|---|---|
| *Build container image* | `ghcr.io/karlandreasa/woof` (hela systemet) | lång |
| *Build app images* | `woof-xfce`, `woof-kde`, `woof-wolf` (bara när `apps/` ändras) | medel |
| *Build testpaket* | `woof-seatd` + skript och systemfiler, som release `testpaket` (när `seatd/` eller `system_files/` ändras) | några minuter |
| *Build disk images* (manuellt) | qcow2 och installations-ISO | lång |

**Kontrollera att paketen `woof`, `woof-xfce`, `woof-kde` och `woof-wolf` är publika** (GitHub →
profilen → *Packages* → paketet → *Package settings* → *Change visibility*).

*Valfritt:* signering. `cosign generate-key-pair`, lägg `cosign.pub` i repot och `cosign.key`
som hemligheten `SIGNING_SECRET`. Utan hemligheten hoppas signeringen över.

## 2a. Installera på en USB-SSD

Från valfri Linux-dator med Podman (t.ex. Bazzite):

```bash
sudo ./install-to-ssd.sh
```

Skriptet visar vilken disk systemet är startat från, listar diskarna och låter dig välja.
Systemdisken och monterade diskar går inte att välja, och du bekräftar med diskens
serienummer. Disken formateras med **btrfs och zstd-komprimering** (krävs för dedup).
Starta sedan datorn från SSD:n via startmenyn (ofta F12, F8 eller Esc).
**Secure Boot måste vara avstängt.**

## 2b. Installera bredvid Windows (ISO)

För en disk där Windows ska vara kvar, t.ex. i stället för en annan Linux-installation.

1. Ta en säkerhetskopia. Ha **BitLocker-återställningsnyckeln** till hands: Windows frågar
   ofta efter den när Secure Boot stängs av.
2. Kör *Build disk images* i Actions och ladda ner artefakten `woof-anaconda-iso` (ca 5 GB).
   Skriv ISO:n till ett USB-minne (minst 8 GB) med Fedora Media Writer, balenaEtcher eller
   Rufus i dd-läge.
3. Stäng av Secure Boot och starta från USB-minnet. Installationsprogrammet är Fedoras
   (Anaconda).
4. *Installation Destination* → disken → *Automatic* → *Reclaim space*: ta bort **bara**
   den gamla Linux-installationens partitioner. Rör inte Windows (NTFS) eller
   EFI-partitionen. Välj schemat **Btrfs** (krävs för dedup).
5. Woof hamnar i datorns startmeny bredvid Windows Boot Manager. Välj system med
   startmenyns tangent eller ställ in standard i BIOS. Den gamla Linux-posten i startmenyn
   kan tas bort.

## 2c. Installera i Proxmox (med eget grafikkort)

Förutsätter att PCI-genomkoppling (IOMMU) redan fungerar på Proxmox-värden.

1. Kör *Build disk images* och ladda ner artefakten `woof-qcow2` (btrfs). Lägg gärna in din
   SSH-nyckel i `disk_config/disk.toml` först.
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
6. Nätverk: VM:ens nätverkskort på `vmbr0`.

## 3. Första start

1. Skärmen är svart en stund medan Woof gör i ordning:
   - På Nvidia byggs Wolfs drivrutinsvolym (laddar ner Nvidias drivrutin, några minuter).
   - Wolf och skrivbordsavbildningarna hämtas.
2. Skrivbordet dyker upp på första skärmen med alla tangentbord och möss.
3. Öppna webbgränssnittet från en annan dator: **`http://<datorns-ip>:8090/`**
   (t.ex. via Tailscale). Inloggning: **`admin`** / **`JesusRules!`**. Byt under *Inloggning*.

Följ förloppet: `journalctl -fu woof-prepare -u woof-network -u wolf -u woof-seatd`

## 4. Använda

### Platser
*Platser* → *+ Ny plats*: användare, skärm, upplösning, ljud och om den ska visas lokalt vid
start → *Spara*. Koppla tangentbord och mus under *Enheter*. Under *Just nu* slår du av och
på den lokala visningen, ser hur många Moonlight-klienter som är anslutna och kan koppla från dem.

*VRR* låter bilden följa spelets takt, upp till platsens Hz. Skrivbordet startas om när du ändrar
valet. I Moonlight behöver klientens skärm VRR; stäng av V-Sync och bildjämning (frame pacing) där.

*Moonlight ändrar* bestämmer om skrivbordet får Moonlight-klientens upplösning medan det körs: bara
när ingen skärm är ansluten (förvalt), alltid eller aldrig. Programmen fortsätter att köra.

*Inställningar* → *Riktiga tidsstämplar i Moonlight* kan ge jämnare rörelser när nätet är ojämnt.
Av från början; Wolf och alla skrivbord startas om när du ändrar.

### Användare
*Användare* → *+ Ny användare*: namn, skrivbord och inloggning (*Sifferkod*, *Lösenord* eller
*Ingen*). Sifferkoden kan skrivas som ett ord: "woof" blir 9663, som på en telefon. Ett namnbyte
flyttar inga filer. *Ta bort…* raderar användaren och alla filer för alltid.
Fysiska platser frågar inte efter koden.

### Moonlight
- **Para:** lägg till datorn i Moonlight; PIN-rutan dyker upp i webbgränssnittet under *Moonlight*.
- **Logga in:** välj *Logga in* i Moonlight, sedan användare och kod. Allt går att styra med
  tangentbord, mus, pekskärm och handkontroll. Körs inget skrivbord väljer du KDE, XFCE eller Steam Big Picture.
- **Koppla från** i Moonlight: skrivbordet fortsätter, nästa anslutning får logga in igen.
  **Logga ut** i startmenyn stänger skrivbordet.
- **Fem fel** i rad ger väntetid, som växer för varje nytt fel.
- **Automatisk inloggning** väljs per klient under *Parade klienter*. Den hoppar över koden.

### Kortkommandon

| Var | Kortkommando | Gör |
|---|---|---|
| Lokala skrivbord | Ctrl+Alt+Del | Aktivitetshanteraren |
| Lokala skrivbord | Ctrl+Alt+Del två gånger (inom 5 s) | Starta om just den platsens skrivbord |
| Lokala skrivbord | Ctrl+Alt+F2 / Ctrl+Alt+F1 | Textkonsol / tillbaka |
| XFCE | Ctrl+Shift+Esc | Aktivitetshanteraren |

### Ström
*Inställningar → Skärmar och viloläge*: skärmsläckning (standard 15 min) och viloläge
(standard av). Wake-on-LAN slås på automatiskt på kabel; webbgränssnittet visar MAC-adressen
att väcka (t.ex. från Moonlight på samma nätverk, eller Home Assistant).

### Uppdateringar
- **Automatiskt:** standard mellan 02:00 och 03:00, bara om ingen använt datorn den senaste
  halvtimmen. Omstart sker bara om en ny systemversion hämtats.
- **Manuellt:** knapparna under *Uppdateringar*, eller `sudo bootc upgrade && sudo systemctl reboot`.
- **Tillbaka:** välj föregående version i startmenyn, eller `sudo bootc rollback`.
- Inställningar (`/etc`) och data (`/var`: spel, hemkataloger, Wolf) behålls alltid.

### Snabbt testa ändringar (testpaket)
Ändringar i `seatd/` och `system_files/` byggs också som ett testpaket på några minuter
(*Build testpaket*). Knappen **Hämta testpaket** under *Uppdateringar* lägger in det direkt:
- Bara filer som ändrats läggs in, och bara berörda tjänster startas om. Ändras Wolf eller
  nätverket startas skrivborden om.
- Filer under `/usr` läggs ovanpå det skrivskyddade systemet (`bootc usr-overlay`);
  Wolfs Quadlet läggs i `/run/containers/systemd`.
- Allt gäller **till nästa omstart**. Efter nästa systemuppdatering finns ändringarna i
  systemet på riktigt.
- Paket och dina inställningar (`/etc/woof/seats.toml`) ingår inte; nya paket kräver en
  systemuppdatering.

System installerade före testpaketet har i stället knappen *Hämta testversion av
woof-seatd*. Tryck på den en gång, så får du en woof-seatd med testpaket-knappen.

Ändringar i `apps/` (skrivborden) används av nya skrivbord när avbildningarna byggts.

### För hand
`/etc/woof/seats.toml` (se kommentarerna i filen) och `sudo woof-seatd list` som visar
skärmar, enheter med färdiga regler, ljudutgångar och Wolf-appar.

## Kända begränsningar

Woof har inte körts på riktig hårdvara än. Mest troligt att behöva justeras: JSON-formatet
mot Wolfs API, visarens bildformat, lobby-anslutningen och nätverket.

- **Ljud på flera HDMI/DP-skärmar samtidigt** kräver ofta pro-audio-läget. Då heter utgångarna
  "Pro 1", "Pro 2" osv. och väljs för hand per plats.
- **En skärm per plats.** Utökat skrivbord över flera skärmar kräver ändringar i Wolf (fas 2).
- **Den lokala visningen** har en egen liten tom Wolf-compositor i bakgrunden (för sessionen
  som ansluts till lobbyn). Det kostar lite.
- **Ändrat tangentbord/språk** gäller nya skrivbord; starta om platserna för att ändra de som körs.
- **Viloläge** avbryter pågående nedladdningar (t.ex. i Steam). Hibernation stöds inte.
- **Dedup** kräver att disken installerats med btrfs (installationsskriptet och qcow2 gör det;
  i ISO-installationen väljer du Btrfs själv). zstd-komprimering slås på automatiskt vid start
  när systemdisken är btrfs.
- **Inte med än:** webbkamera och mikrofon per plats, VRAM-varning.
- **Wolfs zero-copy är avstängt** (`WOLF_USE_ZERO_COPY=FALSE`) för att lokala skärmar ska få
  bildrutorna i vanligt minne. Det kostar lite CPU, även för Moonlight.
- **Secure Boot** måste vara avstängt.

## Felsökning

```bash
systemctl status woof-prepare woof-network wolf woof-seatd woof-sway
journalctl -u wolf -b                 # Wolf, inkl. bild- och ljudpipelines
journalctl -u woof-seatd -b           # platser, enheter, ström, uppdateringar
cat /run/woof/wolf.env /run/woof/network.env
sudo woof-seatd list
sudo bootc status
```

## Byggt på

- [Wolf / Games on Whales](https://github.com/games-on-whales) – streaming, sessioner, lobbies och appar
- [Universal Blue image-template](https://github.com/ublue-os/image-template) – bygge och
  diskavbildningar (Apache-2.0, se `LICENSE`); Nvidia via [ublue-os/akmods](https://github.com/ublue-os/akmods)
- [bees](https://github.com/Zygo/bees) – dedup på btrfs
- Tangentbordstabellen i `seatd/src/keymap.rs` är härledd ur
  [inputtino](https://github.com/games-on-whales/inputtino)

---
SERVAND.se
