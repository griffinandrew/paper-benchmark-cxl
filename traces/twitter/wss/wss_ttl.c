/* wss_ttl.c -- TTL-aware read-through working set of a 25-byte record trace.
 * Models an infinite read-through cache that honours TTLs, as --native-time replay would:
 * a get fills the object (size v) when the key was never filled or its TTL has expired;
 * a hit never rewrites or extends it. An object filled at second s with ttl T is live for
 * [s, s+T). ttl 0 never expires. Reports live bytes/objects and the running peak at record
 * checkpoints, plus fills (the infinite-cache miss count under TTL).
 * Record: <Q ts_ms><B cmd><Q key><I vsize><I ttl_s>, little endian, stdin.
 * build: cc -O3 -march=native -o wss_ttl wss_ttl.c */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <inttypes.h>
#include <time.h>
#define NEVER 0xFFFFFFFFu
static uint64_t *K; static uint32_t *E; static uint64_t CAP, CNT;
static void grow(void){
    uint64_t oc=CAP,*oK=K; uint32_t*oE=E; uint64_t nc=CAP*2;
    K=calloc(nc,8); E=malloc(nc*4);
    if(!K||!E){ fprintf(stderr,"OOM\n"); exit(2); }
    CAP=nc;
    for(uint64_t j=0;j<oc;j++) if(oK[j]){
        uint64_t k=oK[j],i=(k*0x9E3779B97F4A7C15ULL)&(CAP-1);
        while(K[i]) i=(i+1)&(CAP-1);
        K[i]=k; E[i]=oE[j]; }
    free(oK); free(oE); }
/* returns slot; *isnew set when inserted */
static inline uint64_t slot(uint64_t k, int *isnew){
    if(!k) k=0x9E3779B97F4A7C15ULL;
    uint64_t i=(k*0x9E3779B97F4A7C15ULL)&(CAP-1);
    for(;;){ uint64_t c=K[i];
        if(c==k){ *isnew=0; return i; }
        if(!c){ K[i]=k; CNT++; *isnew=1;
            if(CNT*10>CAP*6){ grow(); int d; return slot(k,&d); }
            return i; }
        i=(i+1)&(CAP-1); } }
int main(int argc,char**argv){
    const char*lab=argc>1?argv[1]:"?";
    static const uint64_t cps[]={1000000,5000000,10000000,20000000,50000000,100000000,
        200000000,300000000,500000000,750000000,1000000000,1250000000,1500000000,1750000000};
    size_t ncp=sizeof cps/sizeof cps[0], ci=0;
    CAP=1ULL<<24; K=calloc(CAP,8); E=malloc(CAP*4);
    const uint64_t WS=1u<<23; /* seconds (~97 days). Must exceed trace span + max ttl: a 30-day ttl
                                  * reaches s+ttl ~2.78M s, past the old 2^21 wheel. */
    uint64_t *wb=calloc(WS,8), *wo=calloc(WS,8);
    if(!K||!E||!wb||!wo){ fprintf(stderr,"OOM\n"); return 2; }
    uint64_t n=0, fills=0, live_b=0, live_o=0, peak_b=0, peak_o=0, peak_b_sec=0, never_b=0, never_o=0;
    uint64_t cur=0; int started=0; time_t t0=time(NULL);
    static unsigned char buf[25*40000]; size_t got;
    printf("label,records,distinct,fills,infinite_cache_miss_ratio,live_gib,live_objects,peak_live_gib,peak_live_objects,peak_at_s,never_expiring_gib,elapsed_s,live_bytes,peak_live_bytes,never_expiring_bytes\n");
    #define ROW() printf("%s,%" PRIu64 ",%" PRIu64 ",%" PRIu64 ",%.6f,%.3f,%" PRIu64 ",%.3f,%" PRIu64 ",%" PRIu64 ",%.3f,%ld,%" PRIu64 ",%" PRIu64 ",%" PRIu64 "\n", \
        lab,n,CNT,fills,n?(double)fills/n:0,live_b/1073741824.0,live_o,peak_b/1073741824.0,peak_o,peak_b_sec,never_b/1073741824.0,(long)(time(NULL)-t0),live_b,peak_b,never_b)
    while((got=fread(buf,1,sizeof buf,stdin))>0){
        for(size_t o=0;o+25<=got;o+=25){
            uint64_t ts,key; uint32_t v,ttl;
            memcpy(&ts,buf+o,8); memcpy(&key,buf+o+9,8); memcpy(&v,buf+o+17,4); memcpy(&ttl,buf+o+21,4);
            uint64_t s=ts/1000;
            if(!started){ cur=s; started=1; }
            if(s>=WS-8000){ fprintf(stderr,"timestamp beyond wheel\n"); return 3; }
            while(cur<s){ cur++; live_b-=wb[cur]; live_o-=wo[cur]; }
            n++;
            int isnew; uint64_t i=slot(key,&isnew);
            if(isnew || (E[i]!=NEVER && s>=E[i])){
                fills++; live_b+=v; live_o++;
                if(ttl){ uint64_t e=s+ttl;
                    if(e>=WS){ fprintf(stderr,"expiry second %" PRIu64 " beyond wheel\n",e); return 3; }
                    E[i]=(uint32_t)e; wb[e]+=v; wo[e]++; }
                else { E[i]=NEVER; never_b+=v; never_o++; }
                if(live_b>peak_b){ peak_b=live_b; peak_b_sec=s; }
                if(live_o>peak_o) peak_o=live_o;
            }
            if(ci<ncp && n==cps[ci]){ ROW(); fflush(stdout); ci++; }
        }
    }
    ROW();
    return 0;
}
