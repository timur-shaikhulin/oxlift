// Locals read and written as bytes: a scalar read or
// written as another type of its size (SQLite's `*(i64*)&iKey`), whole
// memcpy / memset of a local, and struct or union locals reached only
// through their members and whole copies are Rust locals (a scalar; a
// record's bytes through its views). Each must give the C build's output.
#include <stdio.h>
#include <string.h>

typedef unsigned long long u64;
typedef long long i64;

static i64 as_signed(u64 x) {
  u64 k = x;
  return *(i64 *)&k;            // type punning through the address
}

static double bits_to_double(u64 b) {
  double r;
  memcpy(&r, &b, sizeof r);     // between two locals
  return r;
}

static u64 double_to_bits(double d) {
  u64 b;
  memcpy(&b, &d, 8);
  return b;
}

static int read_unaligned(const unsigned char *p) {
  int v;
  memcpy(&v, p + 1, sizeof v);  // from memory into a local
  return v;
}

static void write_unaligned(unsigned char *p, int v) {
  memcpy(p + 3, &v, sizeof v);  // from a local into memory
}

struct point { int x, y; };
union value { i64 i; double r; struct point pt; };
struct cell { unsigned char kind; unsigned flag : 1, size : 7; struct point at; union value v; };

static struct point origin = {7, 8};

static int sum_cell(int k) {
  struct cell c;
  memset(&c, 0, sizeof c);     // whole memset
  c.kind = (unsigned char)k;
  c.flag = 1;
  c.size = 100;
  c.at.x = k * 2;
  c.at.y = -k;
  c.v.i = 1;
  struct cell d = c;           // a struct copy between locals
  d.v.r = 0.5;
  d.at = origin;               // a member record from memory
  return c.kind + c.flag + c.size + c.at.x + c.at.y + (int)c.v.i + d.at.x + d.at.y + (int)(d.v.r * 4) + d.size;
}

static union value lookahead(i64 i) {
  union value u;
  u.i = i;
  union value w;
  memcpy(&w, &u, sizeof w);    // a union copied by memcpy
  w.pt.y += 1;
  return w;
}

// a scalar member filled by memcpy (SQLite's RtreeCoord), a record local
// seen as another record of its layout (a struct passed by value)
union coord { float f; int i; unsigned u; };
struct tok { const char *z; unsigned n; };
struct tok2 { const char *p; unsigned len; };

static unsigned swap_coord(const unsigned char *p) {
  union coord c;
  memcpy(&c.u, p, 4);
  c.u = (c.u >> 24) | ((c.u >> 8) & 0xff00) | ((c.u & 0xff00) << 8) | (c.u << 24);
  return c.u + (unsigned)c.i;
}

static unsigned tok_len(void) {
  struct tok t = {"abc", 3};
  struct tok2 *v = (struct tok2 *)&t;
  return v->len + (unsigned)(v->p[1] - 'a');
}

int main(void) {
  unsigned char cb[4] = {1, 2, 3, 4};
  printf("coord %u tok %u\n", swap_coord(cb), tok_len());
  printf("signed %lld\n", as_signed(0xffffffffffffff85ull));
  printf("double %.3f bits %llx\n", bits_to_double(0x3ff8000000000000ull), double_to_bits(-2.25));
  unsigned char buf[16];
  for (int i = 0; i < 16; i++)
    buf[i] = (unsigned char)(i * 17);
  printf("read %x\n", read_unaligned(buf));
  write_unaligned(buf, 0x01020304);
  printf("written %d %d %d %d\n", buf[3], buf[4], buf[5], buf[6]);
  printf("cell %d %d\n", sum_cell(3), sum_cell(10));
  union value w = lookahead(0x0000000500000006ll);
  printf("union %d %d %lld\n", w.pt.x, w.pt.y, w.i);
  return 0;
}
