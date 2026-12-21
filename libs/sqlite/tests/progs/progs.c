/* The programs that share one translation of SQLite:
** the shell, speedtest1 and sqllogictest, each with its main renamed
** (libs/sqlite/suites/progs.sh makes a unit per program that includes its source
** with `#define main oxlift_NAME_main`), and this main, which runs the one
** named by the name it was started under, up to its first dot (sqlite3,
** sqlite3.c, speedtest1.O2, ...): the scripts run them by their old names.
*/
#include <string.h>
#include <stdio.h>
int oxlift_shell_main(int, char **);
int oxlift_speedtest1_main(int, char **);
int oxlift_sqllogictest_main(int, char **);
int main(int argc, char **argv) {
  const char *n = strrchr(argv[0], '/');
  n = n ? n + 1 : argv[0];
  size_t k = strcspn(n, ".");
  if (k == 7 && !strncmp(n, "sqlite3", 7)) return oxlift_shell_main(argc, argv);
  if (k == 10 && !strncmp(n, "speedtest1", 10)) return oxlift_speedtest1_main(argc, argv);
  if (k == 12 && !strncmp(n, "sqllogictest", 12)) return oxlift_sqllogictest_main(argc, argv);
  fprintf(stderr, "progs: run as sqlite3, speedtest1 or sqllogictest (not %s)\n", n);
  return 2;
}
