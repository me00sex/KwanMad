#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* C mirror of the ko-runtime C ABI (crates/ko-runtime/src/lib.rs).
   Names must stay in sync: ko_print_int, ko_print_str, ko_print_float,
   ko_print_bool, ko_print_char, ko_print_newline, ko_panic, ko_abort,
   ko_alloc, ko_free, ko_gc_collect, ko_catch_panics, ko_main. */

void ko_print_int(long long val) { printf("%lld", val); }
void ko_print_str(const char* s) { if (s) fputs(s, stdout); }
void ko_print_float(double val) { printf("%g", val); }
void ko_print_bool(int val) { printf("%s", val ? "true" : "false"); }
void ko_print_char(unsigned int code) { if (code < 128) putchar((int)code); }
void ko_print_newline() { printf("\n"); }
void ko_panic(const char* msg) { fprintf(stderr, "KO panic: %s\n", msg ? msg : "unknown"); exit(1); }
void ko_abort() { abort(); }

void* ko_alloc(unsigned long long size) { return size == 0 ? NULL : malloc((size_t)size); }
void ko_free(void* ptr, unsigned long long size) { (void)size; free(ptr); }
long long ko_gc_collect() { return 0; }
long long ko_main() { return 0; }
