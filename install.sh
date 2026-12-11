#!/bin/sh
# larp-rpc installer for Linux: Discord Rich Presence for GTA VI under larp.
#
#   curl -fsSL https://raw.githubusercontent.com/wildesPepega/larp-rpc/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/wildesPepega/larp-rpc/main/install.sh | sh -s -- --service
#
# Run it as your user; it asks for root (sudo or doas) only for the reading helper and for system
# services. Running it again updates or switches the mode. See --help.
set -eu

REPO=wildesPepega/larp-rpc
API=${LARP_RPC_API:-https://api.github.com/repos/$REPO/releases?per_page=30}
DOWNLOAD=${LARP_RPC_DOWNLOAD:-https://github.com/$REPO/releases/download}
ASSET=larp-rpc-x86_64-linux
HELPER=/usr/local/libexec/larp-rpc/larp-rpc-reader

PREFIX=$HOME/.local/bin
MODE=
TAG=
WANT_HELPER=1
START=1
UNINSTALL=0

usage() {
	cat <<EOF
Usage: install.sh [options]

  --tray        sit in the tray, started on login (default in a desktop session)
  --service     run without a tray as a service: systemd (user), OpenRC, runit or dinit
  --version TAG install this release, e.g. v0.3.0 (default: the newest)
  --prefix DIR  where the program goes (default: ~/.local/bin)
  --no-helper   do not install the reading helper (it needs root)
  --no-start    install, but do not start it now
  --uninstall   remove what this script installed (keeps your config and log)
EOF
}

say() { printf 'larp-rpc: %s\n' "$*"; }
die() {
	printf 'larp-rpc: %s\n' "$*" >&2
	exit 1
}
have() { command -v "$1" >/dev/null 2>&1; }

while [ $# -gt 0 ]; do
	case $1 in
	--tray) MODE=tray ;;
	--service) MODE=service ;;
	--version)
		[ $# -ge 2 ] || die "--version needs a tag"
		TAG=$2
		shift
		;;
	--prefix)
		[ $# -ge 2 ] || die "--prefix needs a folder"
		PREFIX=$2
		shift
		;;
	--no-helper) WANT_HELPER=0 ;;
	--no-start) START=0 ;;
	--uninstall) UNINSTALL=1 ;;
	-h | --help)
		usage
		exit 0
		;;
	*) die "unknown option $1 (see --help)" ;;
	esac
	shift
done

[ "$(id -u)" -ne 0 ] || die "run this as your user, not as root; it asks for root itself where needed"
BIN=$PREFIX/larp-rpc
USER_NAME=$(id -un)
GROUP_NAME=$(id -gn)
USER_ID=$(id -u)
CONFIG_HOME=${XDG_CONFIG_HOME:-$HOME/.config}
DATA_HOME=${XDG_DATA_HOME:-$HOME/.local/share}
SCOPE=$(cat /proc/sys/kernel/yama/ptrace_scope 2>/dev/null || echo 0)

if have sudo; then
	SUDO=sudo
elif have doas; then
	SUDO=doas
else
	SUDO=
fi
as_root() {
	[ -n "$SUDO" ] || die "this step needs root, and neither sudo nor doas is installed"
	$SUDO "$@"
}

fetch() {
	if have curl; then
		curl -fsSL --retry 2 -o "$2" "$1"
	elif have wget; then
		wget -q -O "$2" "$1"
	else
		die "needs curl or wget"
	fi
}

sha256() {
	if have sha256sum; then
		sha256sum "$1" | cut -d' ' -f1
	else
		shasum -a 256 "$1" | cut -d' ' -f1
	fi
}

init_system() {
	if [ -d /run/systemd/system ]; then
		echo systemd
	elif have dinitctl && [ -d /etc/dinit.d ]; then
		echo dinit
	elif have openrc-run || [ -d /run/openrc ]; then
		echo openrc
	elif have sv && { [ -d /etc/sv ] || [ -d /etc/runit ]; }; then
		echo runit
	else
		echo none
	fi
}

stop_running() {
	if have pkill; then
		pkill -x larp-rpc 2>/dev/null || true
	fi
	sleep 1
}

# --- what each mode leaves on the system ------------------------------------------------------

remove_tray() {
	rm -f "$CONFIG_HOME/autostart/larp-rpc.desktop"
}

remove_services() {
	unit=$CONFIG_HOME/systemd/user/larp-rpc.service
	if [ -f "$unit" ]; then
		systemctl --user disable --now larp-rpc.service 2>/dev/null || true
		rm -f "$unit"
		systemctl --user daemon-reload 2>/dev/null || true
	fi
	if [ -f "$CONFIG_HOME/dinit.d/larp-rpc" ]; then
		dinitctl --user disable larp-rpc 2>/dev/null || true
		dinitctl --user stop larp-rpc 2>/dev/null || true
		rm -f "$CONFIG_HOME/dinit.d/larp-rpc"
	fi
	if [ -f /etc/dinit.d/larp-rpc ]; then
		as_root dinitctl disable larp-rpc 2>/dev/null || true
		as_root dinitctl stop larp-rpc 2>/dev/null || true
		as_root rm -f /etc/dinit.d/larp-rpc /etc/dinit.d/larp-rpc.env
	fi
	if [ -f /etc/init.d/larp-rpc ]; then
		as_root rc-service larp-rpc stop 2>/dev/null || true
		as_root rc-update del larp-rpc default 2>/dev/null || true
		as_root rm -f /etc/init.d/larp-rpc
	fi
	if [ -d /etc/sv/larp-rpc ]; then
		for d in /var/service /run/runit/service /etc/runit/runsvdir/default; do
			[ -L "$d/larp-rpc" ] && as_root rm -f "$d/larp-rpc"
		done
		sleep 1
		as_root rm -rf /etc/sv/larp-rpc
	fi
}

remove_menu_entry() {
	rm -f "$DATA_HOME/applications/larp-rpc.desktop" \
		"$DATA_HOME/icons/hicolor/256x256/apps/larp-rpc.png"
}

if [ "$UNINSTALL" = 1 ]; then
	stop_running
	remove_services
	remove_tray
	remove_menu_entry
	rm -f "$BIN"
	if [ -e "$HELPER" ]; then
		say "removing the reading helper (needs root)"
		as_root rm -rf "$(dirname "$HELPER")"
	fi
	say "removed. Your settings and log stay in $CONFIG_HOME/larp-rpc and $DATA_HOME/larp-rpc."
	exit 0
fi

# --- download -------------------------------------------------------------------------------

case $(uname -m) in
x86_64 | amd64) ;;
*) die "only x86-64 Linux is supported" ;;
esac

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM

if [ -z "$TAG" ]; then
	fetch "$API" "$TMP/releases.json"
	# the newest stable release, else the newest prerelease (the list comes newest first)
	TAG=$(tr ',' '\n' <"$TMP/releases.json" | awk -F'"' '
		/"tag_name":/ { tag = $4 }
		/"draft":/ { draft = ($0 ~ /true/) }
		/"prerelease":/ {
			if (!draft) {
				if ($0 ~ /false/) { if (stable == "") stable = tag }
				else if (pre == "") pre = tag
			}
		}
		END { if (stable != "") print stable; else print pre }')
	[ -n "$TAG" ] || die "found no release at $API"
fi

say "downloading $TAG"
fetch "$DOWNLOAD/$TAG/$ASSET" "$TMP/$ASSET"
fetch "$DOWNLOAD/$TAG/SHA256SUMS" "$TMP/SHA256SUMS"
WANT=$(awk -v f="$ASSET" '$2 == f || $2 == "*" f { print $1 }' "$TMP/SHA256SUMS")
GOT=$(sha256 "$TMP/$ASSET")
[ -n "$WANT" ] || die "SHA256SUMS of $TAG has no line for $ASSET"
[ "$WANT" = "$GOT" ] || die "checksum mismatch for $ASSET: got $GOT, expected $WANT"

# --- program --------------------------------------------------------------------------------

mkdir -p "$PREFIX"
chmod 755 "$TMP/$ASSET"
stop_running
mv -f "$TMP/$ASSET" "$BIN.new"
mv -f "$BIN.new" "$BIN"
say "installed $BIN ($("$BIN" --version </dev/null))"
case :$PATH: in
*:"$PREFIX":*) ;;
*) say "note: $PREFIX is not in your PATH" ;;
esac

# --- reading helper -------------------------------------------------------------------------

has_cap() {
	if have getcap; then
		getcap "$1" 2>/dev/null | grep -q cap_sys_ptrace
	elif [ -x /usr/sbin/getcap ]; then
		/usr/sbin/getcap "$1" 2>/dev/null | grep -q cap_sys_ptrace
	else
		return 1
	fi
}

if [ "$SCOPE" = 0 ]; then
	say "kernel.yama.ptrace_scope is 0: no reading helper needed"
elif [ "$WANT_HELPER" = 0 ]; then
	say "no reading helper: the tray offers to install it when the game runs"
elif [ -x "$HELPER" ] && has_cap "$HELPER"; then
	say "reading helper already installed ($HELPER)"
elif [ -z "$SUDO" ]; then
	say "no sudo or doas: the tray offers to install the reading helper when the game runs"
else
	say "installing the reading helper $HELPER (needs root): a copy of larp-rpc with"
	say "CAP_SYS_PTRACE that only reads your own larp.exe processes"
	as_root install -Dm755 "$BIN" "$HELPER"
	if ! as_root setcap cap_sys_ptrace=ep "$HELPER"; then
		die "setcap failed; install libcap (Arch, Fedora: libcap; Debian, Ubuntu: libcap2-bin) and run this again"
	fi
fi

# --- mode -----------------------------------------------------------------------------------

if [ -z "$MODE" ]; then
	if [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ]; then MODE=tray; else MODE=service; fi
fi

if [ "$MODE" = tray ]; then
	remove_services
	"$BIN" autostart on >/dev/null </dev/null
	mkdir -p "$DATA_HOME/applications" "$DATA_HOME/icons/hicolor/256x256/apps"
	"$BIN" --write-icon "$DATA_HOME/icons/hicolor/256x256/apps/larp-rpc.png" </dev/null
	cat >"$DATA_HOME/applications/larp-rpc.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=larp-rpc
Comment=Discord Rich Presence for GTA VI under larp
Exec="$BIN"
Icon=larp-rpc
Terminal=false
Categories=Game;Utility;
EOF
	say "starts in the tray on login (menu: Start on login)"
	if [ "$START" = 1 ]; then
		if [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ]; then
			if have setsid; then
				setsid "$BIN" >/dev/null 2>&1 </dev/null &
			else
				nohup "$BIN" >/dev/null 2>&1 </dev/null &
			fi
			say "started; look for the sun in your tray"
		else
			say "no desktop session here: it starts with your next login"
		fi
	fi
	exit 0
fi

# service mode
remove_tray
if [ "$SCOPE" != 0 ] && ! [ -x "$HELPER" ]; then
	say "warning: without the reading helper a service cannot read the game"
fi
INIT=$(init_system)
RUNTIME=/run/user/$USER_ID
case $INIT in
systemd)
	mkdir -p "$CONFIG_HOME/systemd/user"
	cat >"$CONFIG_HOME/systemd/user/larp-rpc.service" <<EOF
[Unit]
Description=Discord Rich Presence for GTA VI under larp
Documentation=https://github.com/$REPO

[Service]
ExecStart=$BIN --no-tray
Restart=on-failure
RestartSec=10
# 78: a setup problem (bad config, cannot read the game); restarting does not help
RestartPreventExitStatus=78

[Install]
WantedBy=default.target
EOF
	systemctl --user daemon-reload
	if [ "$START" = 1 ]; then
		systemctl --user enable --now larp-rpc.service
		systemctl --user restart larp-rpc.service
	else
		systemctl --user enable larp-rpc.service
	fi
	say "systemd user service larp-rpc.service (journalctl --user -u larp-rpc -f)"
	;;
dinit)
	if dinitctl --user list >/dev/null 2>&1; then
		mkdir -p "$CONFIG_HOME/dinit.d"
		cat >"$CONFIG_HOME/dinit.d/larp-rpc" <<EOF
type = process
command = $BIN --no-tray
restart = true
EOF
		dinitctl --user enable larp-rpc
		say "dinit user service larp-rpc"
	else
		as_root sh -c "cat >/etc/dinit.d/larp-rpc.env" <<EOF
HOME=$HOME
XDG_RUNTIME_DIR=$RUNTIME
EOF
		as_root sh -c "cat >/etc/dinit.d/larp-rpc" <<EOF
type = process
command = $BIN --no-tray
run-as = $USER_NAME
env-file = /etc/dinit.d/larp-rpc.env
restart = true
EOF
		as_root dinitctl enable larp-rpc
		say "dinit service larp-rpc (runs as $USER_NAME)"
	fi
	;;
openrc)
	as_root sh -c "cat >/etc/init.d/larp-rpc" <<EOF
#!/sbin/openrc-run
description="Discord Rich Presence for GTA VI under larp"
command="$BIN"
command_args="--no-tray"
command_user="$USER_NAME:$GROUP_NAME"
command_background=true
pidfile="/run/larp-rpc.pid"
export HOME="$HOME" XDG_RUNTIME_DIR="$RUNTIME"

depend() {
	need localmount
}
EOF
	as_root chmod 755 /etc/init.d/larp-rpc
	as_root rc-update add larp-rpc default
	[ "$START" = 0 ] || as_root rc-service larp-rpc restart
	say "OpenRC service larp-rpc (runs as $USER_NAME)"
	;;
runit)
	as_root mkdir -p /etc/sv/larp-rpc
	as_root sh -c "cat >/etc/sv/larp-rpc/run" <<EOF
#!/bin/sh
exec chpst -u $USER_NAME:$GROUP_NAME env HOME=$HOME XDG_RUNTIME_DIR=$RUNTIME $BIN --no-tray 2>&1
EOF
	as_root chmod 755 /etc/sv/larp-rpc/run
	linked=0
	for d in /var/service /run/runit/service /etc/runit/runsvdir/default; do
		if [ -d "$d" ]; then
			as_root ln -sfn /etc/sv/larp-rpc "$d/larp-rpc"
			linked=1
		fi
	done
	[ "$linked" = 1 ] || die "found no runit service folder to enable /etc/sv/larp-rpc in"
	say "runit service larp-rpc (runs as $USER_NAME)"
	;;
*)
	die "found no supported service manager (systemd, dinit, OpenRC, runit); use --tray"
	;;
esac
