#!@RCD_SCRIPTS_SHELL@
#
# $NetBSD$
#
# PROVIDE: zchat_core
# REQUIRE: DAEMON NETWORKING
# KEYWORD: shutdown
#
# /etc/rc.conf:
#   zchat_core=YES
#   zchat_core_runas=alice      # account whose ~/.config/zchat-core is used
# Output goes to syslog (tag zchat-core).

$_rc_subr_loaded . /etc/rc.subr

name="zchat_core"
rcvar=$name
command="@PREFIX@/bin/zchat-core"
procname="${command}"
start_cmd="zchat_core_start"

zchat_core_start()
{
	if [ -z "${zchat_core_runas}" ]; then
		echo "zchat_core: set zchat_core_runas in /etc/rc.conf" >&2
		return 1
	fi
	echo "Starting ${name}."
	su -l "${zchat_core_runas}" -c \
		"nohup ${command} serve 2>&1 | logger -t zchat-core >/dev/null 2>&1 &"
}

load_rc_config $name
run_rc_command "$1"
