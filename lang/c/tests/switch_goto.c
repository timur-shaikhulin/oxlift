// A switch in a loop that is entered at two places (a goto from one case
// into another, or past the loop's head): the switch stays a `match`, as in
// C, and the program does the same.
#include <stdio.h>

// an interpreter: cases that go on in another one, also back
static int run(const unsigned char *pc, int x, int *fuel) {
  int acc = 1;
  if (x & 1)
    goto add;                   // (the loop's second way in)
  for (;;) {
    if (--*fuel < 0)
      return -acc;
    switch (*pc++ % 12) {
    case 0:
      return acc;
    case 1:
    add:
      acc += x;
      if (acc % 7 == 3)
        goto twice;
      break;
    case 2:
    case 3:
      acc -= 5;
      break;
    case 4:
    twice:
      acc = acc * 2 % 10007;
      if (acc % 5 == 1)
        goto add;
      break;
    case 5:
      pc -= acc & 1 ? 3 : 1;
      if (--*fuel > 0)
        goto twice;
      break;
    case 9:
      x++;
      continue;
    default:
      acc ^= pc[-1];
    }
    x ^= acc & 3;
  }
}

// the switch itself goes back to both ways in
static unsigned machine(unsigned x, unsigned n) {
  unsigned y = 7;
  switch (x % 3) {
  case 0: goto a;
  case 1: goto b;
  }
  return x;
a:
  if (!n--)
    return x ^ y;
  x = x * 5 + 1;
  switch (x % 6) {
  case 0: case 3: goto b;
  case 1: goto a;
  case 2: y += x; goto b;
  case 5: return y;
  }
b:
  if (!n--)
    return x + y;
  y ^= x >> 2;
  switch ((x + y) % 5) {
  case 0: x++; goto a;
  case 1: x += 2; goto b;
  case 4: goto a;
  default: x += y; goto b;
  }
}

int main(void) {
  static const unsigned char code[] = {3, 2, 1, 4, 9, 1, 6, 5, 11, 1, 4, 2, 7, 1, 9, 5, 4, 1, 0, 0};
  for (int x = 0; x < 12; x++) {
    int fuel = 60, r = run(code + x % 4 + 3, x, &fuel);
    printf("%d %d\n", r, fuel);
  }
  for (unsigned x = 0; x < 12; x++)
    printf("%u\n", machine(x, 40));
  return 0;
}
