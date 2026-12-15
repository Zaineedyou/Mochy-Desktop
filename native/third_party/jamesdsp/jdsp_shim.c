/* Host glue plus libjamesdsp's partition selection, copied from jdspController.c:
 * the benchmark tables and selectConvPartitions below are upstream's, verbatim
 * apart from the static qualifier on the tables; the lock and lifecycle
 * helpers are this host's own. */
#include "jdsp_header.h"

#include <math.h>
#include <stdio.h>
#include <string.h>

static double convbench_c0[MAX_BENCHMARK] = { 2.4999999e-05f,4.9999999e-05f,9.9999997e-05f,0.0002f,0.0005f,0.001f,0.0021f,0.0057f,0.0126f,0.0293f };
static double convbench_c1[MAX_BENCHMARK] = { 3.1249999e-06f,6.2499998e-06f,1.2500000e-05f,2.4999999e-05f,4.9999999e-05f,9.9999997e-05f,0.0002f,0.0004f,0.0009f,0.0019f };

int selectConvPartitions(JamesDSPLib *jdsp, unsigned int impulseLengthActual, unsigned int *seg2Len)
{
	double tau_s, tau_m;
	int mflen_best = 256;
	int num_s, num_m;
	int latency = jdsp->blockSize;
	int type_best = 1, begin_m, end_m;
	int s = (int)log2(latency) - 6;
	if (s < 0)
	{
		printf("Latency must not smaller than 64\n");
		return 1;
	}
	double cpu_load;
	double cpu_load_best = 1e12;
	// performance prediction with 2 segment lengths
	begin_m = 1;
	end_m = MAX_BENCHMARK - s;
	for (int m = begin_m; m < end_m; m++)
	{
		int mflen = latency << m;
		num_s = 2 * mflen / latency;
		num_m = (int)ceil((impulseLengthActual - num_s * latency) / (double)mflen);
		if (num_m < 1)
			num_m = 1;
		tau_s = convbench_c0[s] + convbench_c1[s] * num_s;
		tau_m = convbench_c0[s + m] + convbench_c1[s + m] * num_m;
		cpu_load = 400.0 * (tau_s * mflen / latency + tau_m) * jdsp->fs / (double)mflen;
		if (cpu_load < cpu_load_best)
		{
			cpu_load_best = cpu_load;
			mflen_best = mflen;
			type_best = 2;
		}
	}
	// performance prediction with 1 segment length
	num_s = (int)ceil(impulseLengthActual / (double)latency);
	tau_s = convbench_c0[s] + convbench_c1[s] * num_s;
	cpu_load = 400.0 * tau_s * jdsp->fs / (double)latency;

	if (cpu_load < cpu_load_best)
	{
		cpu_load_best = cpu_load;
		type_best = 1;
	}
	*seg2Len = mflen_best;
	return type_best;
}

void jdsp_lock(JamesDSPLib *jdsp)
{
	pthread_mutex_lock(&jdsp->lock);
}

void jdsp_unlock(JamesDSPLib *jdsp)
{
	pthread_mutex_unlock(&jdsp->lock);
}

JamesDSPLib *mochy_jdsp_new(unsigned int blockSize, double fs)
{
	JamesDSPLib *jdsp = (JamesDSPLib *)calloc(1, sizeof(JamesDSPLib));
	if (!jdsp)
		return NULL;
	pthread_mutex_init(&jdsp->lock, NULL);
	jdsp->blockSize = blockSize;
	jdsp->fs = (float)fs;
	jdsp->trueSampleRate = (float)fs;
	Convolver1DConstructor(jdsp);
	return jdsp;
}

void mochy_jdsp_free(JamesDSPLib *jdsp)
{
	if (!jdsp)
		return;
	Convolver1DDestructor(jdsp);
	free(jdsp->impulseResponseStorage.impulseResponse);
	pthread_mutex_destroy(&jdsp->lock);
	free(jdsp);
}

void mochy_jdsp_process(JamesDSPLib *jdsp, float *ioL, float *ioR, unsigned int n)
{
	if (!jdsp->convolverEnabled || !jdsp->conv.process)
		return;
	jdsp->tmpBuffer[0] = ioL;
	jdsp->tmpBuffer[1] = ioR;
	jdsp->conv.process(jdsp, n);
}
