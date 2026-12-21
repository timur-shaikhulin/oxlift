// Records C lays out past their type or reinterprets: a trailing array C
// runs past, flexible arrays, two unrelated records over the same bytes, a
// record inside a union, a global another global points to, #pragma pack.
// Each through its views; each must give the C build's output.
#include <stdio.h>
#include <stdlib.h>
#include <stddef.h>
#include <string.h>

// a trailing array of records, allocated past its declared length
struct item {
  int key;
  const char *name;
};
struct list {
  int n, cap;
  struct item a[1];
};

static struct list *list_add(struct list *l, int key, const char *name) {
  if (!l || l->n == l->cap) {
    int cap = l ? l->cap * 2 : 2;
    struct list *m = realloc(l, sizeof(struct list) + (cap - 1) * sizeof(struct item));
    if (!l)
      m->n = 0;
    m->cap = cap;
    l = m;
  }
  l->a[l->n].key = key;
  l->a[l->n].name = name;
  l->n++;
  return l;
}

// a flexible array member of scalars
struct str {
  int len;
  char z[];
};

// text past the declared end, inside the struct's padding and beyond,
// then a field written (the shell's EQPGraphRow)
struct row {
  int id, parent;
  struct row *next;
  char z[1];
};

// two unrelated records over the same bytes (a base and its subclass by
// layout, as SQLite's sqlite3_file and unixFile)
struct file {
  const struct methods *m;
};
struct methods {
  int (*size)(struct file *);
};
struct unix_file {
  const struct methods *m;
  int fd;
  long size;
};
static int unix_size(struct file *f) {
  return (int)((struct unix_file *)f)->size;
}
static const struct methods unix_methods = {unix_size};

// a record inside a union
struct pair {
  short a, b;
};
union u {
  struct pair p;
  int i;
};
struct holder {
  int tag;
  union u v;
};

// a global another global points to
struct conf {
  int x;
  const char *s;
};
static struct conf the_conf = {3, "three"};
static struct conf *conf_ptr = &the_conf;

// bit-fields after a char: CIR packs the record (its unit at an odd
// offset), as SQLite's Index and Parse
struct flags {
  void *p;
  unsigned char c;
  unsigned a : 3, b : 9, d : 1;
  int x;
  short s;
};

// a union's struct written through its own view, the record holding it
// then zeroed or copied whole (SQLite's WhereLoop: u.btree, its
// aLTermSpace a trailing array)
struct loop {
  int a;
  union {
    struct {
      short n, m;
      void *p;
    } bt;
    struct {
      int x;
    } vt;
  } u;
  int flags;
  void *term[4];
};

#pragma pack(push, 4)
struct packed4 {
  int a;
  long long b;
  int c;
};
#pragma pack(pop)
struct outer {
  char c;
  struct packed4 p;
};

int main(void) {
  struct list *l = 0;
  static const char *names[] = {"zero", "one", "two", "three", "four", "five", "six"};
  for (int i = 0; i < 7; i++)
    l = list_add(l, i * 10, names[i]);
  int sum = 0;
  for (int i = 0; i < l->n; i++)
    sum += l->a[i].key;
  struct item *it = &l->a[5];
  printf("list n %d cap %d sum %d a[5] %d %s a[6] %s\n", l->n, l->cap, sum, it->key, it->name, l->a[6].name);
  memmove(&l->a[1], &l->a[2], (l->n - 2) * sizeof(struct item));
  l->n--;
  printf("after %d %s %d %s\n", l->a[1].key, l->a[1].name, l->a[5].key, l->a[5].name);
  free(l);

  struct str *s = malloc(sizeof(struct str) + 12);
  s->len = 5;
  strcpy(s->z, "hello");
  s->z[0] = 'j';
  printf("str %d %s\n", s->len, s->z);
  free(s);

  struct row *rw = malloc(sizeof(struct row) + 30);
  rw->id = 1;
  rw->parent = 0;
  memcpy(rw->z, "SEARCH t USING INDEX t_grp", 27);
  rw->next = 0;
  rw->id++;
  printf("row %d %s\n", rw->id, rw->z);
  free(rw);

  struct unix_file *uf = calloc(1, sizeof *uf);
  uf->m = &unix_methods;
  uf->fd = 7;
  uf->size = 4096;
  struct file *f = (struct file *)uf;
  printf("file size %d fd %d\n", f->m->size(f), uf->fd);
  uf->size = 8192;
  printf("file size %d\n", f->m->size(f));
  free(uf);

  struct holder h;
  h.tag = 1;
  h.v.p.a = 1;
  h.v.p.b = 2;
  struct pair *pp = &h.v.p;
  pp->b = 5;
  printf("holder %d %d %d\n", h.tag, h.v.p.a, h.v.p.b);
  h.v.i = 0x00030004;
  printf("holder %d %d\n", h.v.p.a, h.v.p.b);

  conf_ptr->x++;
  printf("conf %d %s %d\n", the_conf.x, conf_ptr->s, conf_ptr == &the_conf);

  struct flags *fl = calloc(2, sizeof *fl);
  fl[1].c = 200;
  fl[1].a = 5;
  fl[1].b = 300;
  fl[1].d = 1;
  fl[1].x = -7;
  fl[1].s = 9;
  fl[1].b += fl[1].a;
  printf("flags %zu %d %d %d %d %d %d\n", sizeof *fl, fl[1].c, fl[1].a, fl[1].b, fl[1].d, fl[1].x, fl[1].s);
  free(fl);

  struct loop *lp = malloc(sizeof *lp), *lq = malloc(sizeof *lq);
  memset(lp, 0, sizeof *lp);
  lp->u.bt.n = 5;
  lp->a = 1;
  memset(lp, 0, sizeof *lp);
  printf("loop zeroed %d %d\n", lp->u.bt.n, lp->a);
  lp->u.bt.n = 7;
  lp->u.bt.m = 8;
  lp->a = 3;
  lp->term[2] = lp;
  memcpy(lq, lp, sizeof *lq);
  lp->u.bt.n = 9;
  printf("loop copied %d %d %d %d %d\n", lq->u.bt.n, lq->u.bt.m, lq->a, lq->term[2] == lp, lp->u.bt.n);
  memcpy(lq, lp, offsetof(struct loop, flags));
  printf("loop part %d %d\n", lq->u.bt.n, lq->u.vt.x == lp->u.vt.x);
  free(lp);
  free(lq);

  struct outer *o = calloc(1, sizeof *o);
  o->p.a = 1;
  o->p.b = 1LL << 40;
  o->p.c = 3;
  struct packed4 *q = &o->p;
  q->c += 4;
  printf("packed %zu %zu %d %lld %d\n", sizeof(struct outer), sizeof(struct packed4), o->p.a, q->b, o->p.c);
  free(o);
  return 0;
}
