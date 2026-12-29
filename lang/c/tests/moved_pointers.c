// A pointer moved on in a loop and read or written where it now is (issue
// 63): p and p + n + 1 are one variable in the Rust, so p + n must not be
// written again once the variable is set.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define NOINLINE __attribute__((noinline))

struct rec {
  int skip, kind, next, sum;
};

static char list[64] = "A\0BB\0C\0DDDD\0E\0FF\0";

NOINLINE static char *end_while(char *p) {
  while (*p != 0)
    p += strlen(p) + 1;
  return p;
}

NOINLINE static char *end_do(char *p) {
  do
    p += strlen(p) + 1;
  while (*p != 0);
  return p;
}

NOINLINE static int count_for(char *p) {
  int n = 0;
  for (; *p; p += strlen(p) + 1)
    n++;
  return n;
}

NOINLINE static int fields(char *p) {
  int n = 0;
  while (*p) {
    n += *p;
    p += strcspn(p, ",") + 1;
  }
  return n;
}

NOINLINE static char *mark(char *p, int n) {               // stores, not loads
  while (n--) {
    p += strlen(p) + 1;
    p[0] = '#';
  }
  return p;
}

NOINLINE static int two(char *p, char *q) {
  int n = 0;
  while (*p && *q) {
    p += strlen(p) + 1;
    q += strlen(q) + 1;
    n = n * 3 + *p - *q;
  }
  return n;
}

NOINLINE static int chosen(char *p, int c) {               // the step is a choice, on a variable set too
  int n = 0;
  while (*p) {
    size_t l = strlen(p);
    p = (c & 1 ? p + l : p + 1) + 1;
    c >>= 1;
    n = (n * 7 + p[0]) % 10007;
  }
  return n;
}

NOINLINE static int copies(char *p, char *out) {
  int n = 0;
  while (*p) {
    p += strlen(p) + 1;
    memcpy(out + n, p, 4);
    n += 4;
  }
  return n;
}

NOINLINE static int blocks(char *p, size_t k) {            // read in another block than it is moved in
  int n = 0;
  while (*p) {
    size_t l = strlen(p);
    p += l + 1;
    if (l > k)
      n += p[2];
    else
      n -= p[1];
  }
  return n;
}

NOINLINE static int records(struct rec *r, int n) {
  int s = 0;
  while (n--) {
    r += abs(r->skip) + 1;
    s = (s * 5 + r->kind + r->next) % 10007;
    r->sum = s;
  }
  return s;
}

static void show(const char *what, const char *b, int n) {
  printf("%s", what);
  for (int i = 0; i < n; i++)
    printf(" %02x", (unsigned char)b[i]);
  printf("\n");
}

int main(void) {
  printf("while %d\n", (int)(end_while(list) - list));
  printf("do %d\n", (int)(end_do(list) - list));
  printf("for %d\n", count_for(list));
  static char csv[32] = "ab,c,def,,g";
  printf("strcspn %d\n", fields(csv));

  char b[64];
  memcpy(b, list, sizeof b);
  printf("store %d\n", (int)(mark(b, count_for(list) - 2) - b));
  show("stored", b, 24);
  printf("two %d\n", two(list, list + 5));
  printf("chosen %d\n", chosen(list, 5));
  memset(b, 0, sizeof b);
  show("copied", b, copies(list, b));
  printf("blocks %d\n", blocks(list, 1));

  static struct rec r[32];
  for (int i = 0; i < 32; i++)
    r[i] = (struct rec){i % 3, i * 7, i * 11, 0};
  printf("records %d\n", records(r, 9));
  for (int i = 0; i < 32; i++)
    if (r[i].sum)
      printf("sum %d %d\n", i, r[i].sum);
  return 0;
}
