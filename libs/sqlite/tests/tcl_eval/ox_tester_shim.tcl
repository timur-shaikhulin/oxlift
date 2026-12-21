# Test-only shim for driving upstream SQLite TCL test scripts against ox-sqlite.
# Loads libox_sqlite_tcl.so (backed exclusively by ox-sqlite's public API),
# installs minimal stubs ONLY for testfixture-private diagnostic bookkeeping
# required by tester.tcl itself, then sources SQLite's unmodified tester.tcl.

load $::env(OX_SQLITE_TCL_SO) Ox_sqlite_tcl

if {![info exists ::sqlite_open_file_count]} {
  set ::sqlite_open_file_count 0
}
unset -nocomplain ::cmdlinearg
if {![info exists ::argv] || [llength $::argv] == 0} {
  set ::argv [list --testdir= --verbose=0]
}

# Helper stubs solely for tester.tcl startup/teardown (actual C-testfixture hooks
# like testvfs, do_malloc_test, faultsim, crashsql remain undefined intentionally
# so the harness reports honest missing-hook blockers per test file).
proc sqlite3_test_control_pending_byte {args} { return 0 }
proc sqlite3_memdebug_log {args} {}
proc sqlite3_memdebug_backtrace {args} {}
proc sqlite3_memdebug_settitle {args} {}
proc sqlite3_memdebug_dump {args} {}
proc install_malloc_faultsim {args} {}
proc autoinstall_test_functions {args} {}
proc sqlite3_config_memstatus {args} { return 0 }
proc vfs_unlink_test {args} {}
proc working_64bit_int {} { return 1 }
proc sqlite3_connection_pointer {db} { return $db }
proc database_never_corrupt {args} {}
proc extra_schema_checks {args} {}

if {![info exists ::argv0]} {
  set ::argv0 $::env(OX_SQLITE_TEST_SCRIPT)
}
set testdir [file dirname $::argv0]
source $testdir/tester.tcl
