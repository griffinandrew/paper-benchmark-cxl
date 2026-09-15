/* wss_curve.c -- read-through WSS (sum over distinct keys of max value_size, same rule
 * as binwss.c) reported at record-count checkpoints, so the working set can be read
 * for any --trace-limit. Also counts distinct keys and record totals at each point.
 * Record: <Q ts><B cmd><Q key><I vsize><I ttl>, little endian, on stdin.
 * build: cc -O3 -march=native -o wss_curve wss_curve.c */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <inttypes.h>
#include <time.h>

static uint64_t *K; static uint32_t *V; static uint64_t CAP, CNT;
static unsigned __int128 WSS;
static void grow(void){
    uint64_t oc=CAP,*oK=K; uint32_t*oV=V; uint64_t nc=CAP*2;
    K=calloc(nc,8); V=malloc(nc*4);
    if(!K||!V){ fprintf(stderr,"OOM\n"); exit(2); }
    CAP=nc;
    for(uint64_t j=0;j<oc;j++) if(oK[j]){
        uint64_t k=oK[j],i=(k*0x9E3779B97F4A7C15ULL)&(CAP-1);
        while(K[i]) i=(i+1)&(CAP-1);
        K[i]=k; V[i]=oV[j]; }
    free(oK); free(oV); }
static inline void put(uint64_t k, uint32_t v){
    if(!k) k=0x9E3779B97F4A7C15ULL;
    uint64_t i=(k*0x9E3779B97F4A7C15ULL)&(CAP-1);
    for(;;){ uint64_t c=K[i];
        if(c==k){ if(v>V[i]){ WSS += v - V[i]; V[i]=v; } return; }
        if(!c){ K[i]=k; V[i]=v; WSS += v; CNT++; if(CNT*10>CAP*6) grow(); return; }
        i=(i+1)&(CAP-1); } }

int main(int argc,char**argv){
    const char*lab=argc>1?argv[1]:"?";
    static const uint64_t cps[]={1000000,5000000,10000000,20000000,50000000,100000000,
        200000000,300000000,500000000,750000000,1000000000,1250000000,1500000000,1750000000};
    size_t ncp=sizeof cps/sizeof cps[0], ci=0;
    CAP=1ULL<<24; K=calloc(CAP,8); V=malloc(CAP*4);
    if(!K||!V){ fprintf(stderr,"OOM\n"); return 2; }
    uint64_t n=0; unsigned __int128 acc_bytes=0;
    static unsigned char buf[25*40000];
    size_t got; time_t t0=time(NULL);
    printf("label,records,distinct,wss_bytes,wss_gib,accessed_bytes_gib,compulsory_miss,elapsed_s\n");
    while((got=fread(buf,1,sizeof buf,stdin))>0){
        if(got%25){ fprintf(stderr,"short read not multiple of 25\n"); }
        for(size_t o=0;o+25<=got;o+=25){
            uint64_t key; uint32_t vs;
            memcpy(&key,buf+o+9,8); memcpy(&vs,buf+o+17,4);
            n++; acc_bytes+=vs; put(key,vs);
            if(ci<ncp && n==cps[ci]){
                printf("%s,%" PRIu64 ",%" PRIu64 ",%.0Lf,%.3Lf,%.3Lf,%.6f,%ld\n",lab,n,CNT,(long double)WSS,
                    (long double)WSS/1073741824.0L,(long double)acc_bytes/1073741824.0L,(double)CNT/n,(long)(time(NULL)-t0));
                fflush(stdout); ci++; }
        }
    }
    printf("%s,%" PRIu64 ",%" PRIu64 ",%.0Lf,%.3Lf,%.3Lf,%.6f,%ld\n",lab,n,CNT,(long double)WSS,
        (long double)WSS/1073741824.0L,(long double)acc_bytes/1073741824.0L,n?(double)CNT/n:0,(long)(time(NULL)-t0));
    return 0;
}
