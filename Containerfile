# Woof - Wolf but tamed
# Bootc-avbildning: Fedora (Silverblue-bas från Universal Blue) + Nvidia + Sway som osynlig värd
# + Wolf (Games on Whales) + woof-seatd som kopplar Wolf-sessioner till fysiska skärmar.

# Byggkontext som inte hamnar i avbildningen
FROM scratch AS ctx
COPY build_files /
COPY system_files /system_files

# woof-seatd (Rust)
FROM docker.io/library/rust:1-bookworm AS seatd-build
WORKDIR /src/seatd
COPY seatd/ /src/seatd/
# Testpaket-skriptet bäddas in i woof-seatd (include_str!).
COPY system_files/usr/libexec/woof/testpaket /src/system_files/usr/libexec/woof/testpaket
RUN cargo build --release --locked && strip target/release/woof-seatd

# Nvidias drivrutiner (open-varianten, Turing och nyare: RTX 20xx/30xx/40xx/50xx).
# Måste ha samma Fedora-version och kärna som basavbildningen nedan.
FROM ghcr.io/ublue-os/akmods-nvidia-open:main-44 AS nvidia-akmods

# Basavbildning
FROM ghcr.io/ublue-os/silverblue-main:44

COPY --from=seatd-build /src/seatd/target/release/woof-seatd /usr/bin/woof-seatd

RUN --mount=type=bind,from=ctx,source=/,target=/ctx \
    --mount=type=cache,dst=/var/cache \
    --mount=type=cache,dst=/var/log \
    --mount=type=tmpfs,dst=/tmp \
    --mount=type=bind,from=nvidia-akmods,source=/rpms,target=/tmp/akmods-rpms \
    /ctx/build.sh

RUN bootc container lint
