typedef struct obj obj;
int obj_open(const char *zName, obj **ppObj);
int obj_get(obj *p, int *pOut);
const char *obj_name(obj *p);
int obj_write(obj *p, const void *z, int n);
void obj_close(obj *p);
