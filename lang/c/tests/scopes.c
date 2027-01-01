// A local in memory has its address from where its scope begins: in a loop,
// after a jump back before it, in a case of a switch, and when its address
// is kept after the scope (never read then: undefined in C, and here still
// a place in the frame). Each must give the C build's output.
#include <stdio.h>
#include <string.h>

static int calls;

__attribute__((noinline)) static void fill(int *p, int n, int v) {
  calls++;
  for (int i = 0; i < n; i++)
    p[i] = v + i;
}
__attribute__((noinline)) static int sum(const int *p, int n) {
  int s = 0;
  for (int i = 0; i < n; i++)
    s += p[i];
  return s;
}

// each time round its own scope, each time written first
static int in_loop(int n) {
  int total = 0;
  for (int i = 0; i < n; i++) {
    int a[6], one;
    fill(a, 6, i);
    fill(&one, 1, 10 * i);
    total += sum(a, 6) + sum(&one, 1) + sum(a + 2, 3);
  }
  return total;
}

// back to before the declaration
static int jump_back(int n) {
  int total = 0;
again:;
  int x, y[3];
  fill(&x, 1, n);
  fill(y, 3, n + x);
  total += sum(&x, 1) + sum(y + 1, 2);
  if (--n > 0)
    goto again;
  return total;
}

// an interpreter: most of its locals are of a case that seldom runs, and
// a jump from one case into another (two ways into the loop's body)
static int interpret(const char *op, int arg) {
  int acc = 0, err = 0;
  for (; *op; op++) {
    switch (*op) {
    case 'a': {
      int v[4];
      fill(v, 4, arg);
      acc += sum(v, 4);
      break;
    }
    case 'b': {
      struct { int k; int w[5]; } r;
      r.k = acc;
      fill(r.w, 5, r.k);
      acc = sum(r.w, 5) % 1000;
      if (acc & 1)
        goto odd;
      break;
    }
    case 'c': {
      int t;
      fill(&t, 1, acc);
      acc = t + 1;
      break;
    }
    case 'd':
    odd: {
      char text[20];
      snprintf(text, sizeof text, "<%d>", acc);
      acc += (int)strlen(text);
      err++;
      break;
    }
    default:
      acc--;
    }
  }
  return acc * 10 + err;
}

// the address is kept after the scope, not used
static int *kept;
static int keep(int n) {
  int r = 0;
  if (n > 1) {
    int inner[4];
    fill(inner, 4, n);
    kept = &inner[1];
    r = sum(kept, 2);
  }
  {
    int other[4];
    fill(other, 4, 2 * n);
    r += sum(other, 4);
  }
  return r;
}

// a length known only when it runs: the stack's top moves in the function
static int variable(int n) {
  int total = 0;
  for (int i = 1; i <= n; i++) {
    int fixed[3];
    fill(fixed, 3, i);
    int v[i];
    fill(v, i, i);
    total += sum(v, i) + sum(fixed, 3);
  }
  return total;
}

int main(void) {
  printf("%d\n", in_loop(7));
  printf("%d\n", jump_back(5));
  printf("%d\n", interpret("abcdxbbacdbcax", 3));
  printf("%d\n", interpret("bdbdcbxbab", 8));
  printf("%d %d\n", keep(1), keep(6));
  printf("%d\n", variable(9));
  printf("%d\n", calls);
  return 0;
}
