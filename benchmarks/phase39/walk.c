// Phase 39 cache-contention workload: dependent pointer chase over a random cyclic
// permutation of 64-byte lines (latency-bound, prefetchers defeated).
//   walk MIB SECONDS [THREADS [shared|private]]
// Prints one line per thread: millions of loads per second. With THREADS > 1, "shared"
// (default) walks one array from different starting points; "private" gives each thread its
// own array (one process, separate working sets).
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static double now(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return t.tv_sec + t.tv_nsec * 1e-9;
}

static uint64_t *build(size_t n, uint64_t seed)
{
	uint64_t *a = aligned_alloc(4096, n * 64);
	size_t *p = malloc(n * sizeof(*p));

	if (!a || !p)
		exit(1);
	for (size_t i = 0; i < n; i++)
		p[i] = i;
	for (size_t i = n - 1; i > 0; i--) {
		seed ^= seed << 13;
		seed ^= seed >> 7;
		seed ^= seed << 17;
		size_t j = seed % (i + 1), t = p[i];

		p[i] = p[j];
		p[j] = t;
	}
	for (size_t i = 0; i < n; i++)
		a[p[i] * 8] = p[(i + 1) % n] * 8;
	free(p);
	return a;
}

struct arg {
	uint64_t *a;
	size_t n, start;
	double dur, rate;
};

static void *run(void *v)
{
	struct arg *g = v;
	uint64_t idx = g->start * 8, cnt = 0;
	double t0, t1;

	for (int k = 0; k < 1000000; k++)
		idx = g->a[idx];
	t0 = now();
	do {
		for (int k = 0; k < 100000; k++)
			idx = g->a[idx];
		cnt += 100000;
		t1 = now();
	} while (t1 - t0 < g->dur);
	g->rate = cnt / (t1 - t0) / 1e6 + (idx == ~0ull);
	return NULL;
}

int main(int argc, char **argv)
{
	if (argc < 3) {
		fprintf(stderr, "usage: walk MIB SECONDS [THREADS [shared|private]]\n");
		return 2;
	}
	size_t n = (size_t)atoi(argv[1]) * 1024 * 1024 / 64;
	double dur = atof(argv[2]);
	int nt = argc > 3 ? atoi(argv[3]) : 1;
	int priv = argc > 4 && !strcmp(argv[4], "private");
	pthread_t th[64];
	struct arg g[64];
	uint64_t *shared = priv ? NULL : build(n, 88172645463325252ull);

	if (nt < 1 || nt > 64)
		return 2;
	for (int i = 0; i < nt; i++) {
		g[i] = (struct arg){ priv ? build(n, 88172645463325252ull + i) : shared, n,
				     (size_t)i * (n / nt), dur, 0 };
		pthread_create(&th[i], NULL, run, &g[i]);
	}
	for (int i = 0; i < nt; i++) {
		pthread_join(th[i], NULL);
		printf("%.2f\n", g[i].rate);
	}
	return 0;
}
