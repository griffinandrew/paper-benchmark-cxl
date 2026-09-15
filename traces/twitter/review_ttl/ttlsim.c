/* ttlsim.c -- independent TTL-honoured infinite read-through simulator (review of wss_ttl.c).
 * Semantics: every record is a GET; it fills when the key was never filled, or ttl>0 and
 * s >= last_fill_s + ttl (live over [fill, fill+ttl)); ttl==0 never expires; hits never refresh.
 * Design deliberately differs from wss_ttl.c: mmap input, fixed-size table (no growth),
 * explicit used flag (no key-0 remap), splitmix hash, 64-bit expiry arithmetic, and live bytes
 * from a per-second difference array summed AFTER the pass (no expiry wheel).
 * usage: ttlsim file.bin label log2cap */
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <inttypes.h>
#include <fcntl.h>
#include <unistd.h>
#include <sys/mman.h>
#include <sys/stat.h>

typedef struct { uint64_t key; uint32_t size, ttl, first_s, last_s, fill_s, fill2_s, nfill; uint8_t used; } ent;

static inline uint64_t mix(uint64_t x){ x^=x>>30; x*=0xbf58476d1ce4e5b9ULL; x^=x>>27; x*=0x94d049bb133111ebULL; x^=x>>31; return x; }
static int cmpu32(const void*a,const void*b){ uint32_t x=*(const uint32_t*)a,y=*(const uint32_t*)b; return x<y?-1:x>y; }

int main(int argc,char**argv){
    if(argc<4){ fprintf(stderr,"usage\n"); return 1; }
    const char*lab=argv[2]; int lg=atoi(argv[3]);
    int fd=open(argv[1],O_RDONLY); struct stat st; fstat(fd,&st);
    if(st.st_size%25){ fprintf(stderr,"size not multiple of 25\n"); return 1; }
    uint64_t n=st.st_size/25;
    const unsigned char*b=mmap(NULL,st.st_size,PROT_READ,MAP_SHARED,fd,0);
    if(b==MAP_FAILED){ perror("mmap"); return 1; }
    madvise((void*)b,st.st_size,MADV_SEQUENTIAL);
    uint64_t lastts; memcpy(&lastts,b+(n-1)*25,8);
    uint64_t maxs=lastts/1000;
    uint64_t cap=1ULL<<lg, mask=cap-1;
    ent*T=calloc(cap,sizeof(ent));
    int64_t*db=calloc(maxs+2,8),*dob=calloc(maxs+2,8);
    if(!T||!db||!dob){ fprintf(stderr,"OOM\n"); return 2; }
    uint64_t distinct=0,fills=0,fills2=0,badcmd=0,subsec=0,nonmono=0,size_mis=0,ttl_mis=0,beyond=0;
    uint64_t sumreq=0,prevts=0,never_keys=0,never_bytes=0,ttl0_recs=0;
    uint32_t maxnfill=0;
    for(uint64_t i=0;i<n;i++){
        const unsigned char*p=b+i*25;
        uint64_t ts,key; uint32_t v,ttl; uint8_t cmd=p[8];
        memcpy(&ts,p,8); memcpy(&key,p+9,8); memcpy(&v,p+17,4); memcpy(&ttl,p+21,4);
        if(cmd) badcmd++;
        if(ts%1000) subsec++;
        if(ts<prevts) nonmono++;
        prevts=ts;
        uint64_t s=ts/1000;
        if(s>maxs){ beyond++; continue; }
        sumreq+=v; if(!ttl) ttl0_recs++;
        uint64_t h=mix(key)&mask;
        while(T[h].used && T[h].key!=key) h=(h+1)&mask;
        ent*e=&T[h];
        int dofill=0;
        if(!e->used){
            e->used=1; e->key=key; e->size=v; e->ttl=ttl; e->first_s=e->last_s=(uint32_t)s;
            e->fill2_s=(uint32_t)s; fills2++;
            distinct++; dofill=1;
            if(distinct*10>cap*7){ fprintf(stderr,"table too full, raise log2cap\n"); return 3; }
            if(!ttl){ never_keys++; never_bytes+=v; }
        } else {
            if(e->size!=v) size_mis++;
            if(e->ttl!=ttl) ttl_mis++;
            e->last_s=(uint32_t)s;
            if(e->ttl && s >= (uint64_t)e->fill_s + e->ttl) dofill=1;
            if(e->ttl && s >  (uint64_t)e->fill2_s + e->ttl){ fills2++; e->fill2_s=(uint32_t)s; }
        }
        if(dofill){
            fills++; e->fill_s=(uint32_t)s; e->nfill++; if(e->nfill>maxnfill) maxnfill=e->nfill;
            db[s]+=e->size; dob[s]++;
            if(e->ttl){ uint64_t x=s+(uint64_t)e->ttl; if(x<=maxs){ db[x]-=e->size; dob[x]--; } }
        }
    }
    /* live sweep */
    int64_t live=0,lo=0,peak=0,peako=0,peak_at_o=0; uint64_t peak_t=0; long double area=0;
    for(uint64_t t=0;t<=maxs;t++){
        live+=db[t]; lo+=dob[t]; area+=live;
        if(live>peak){ peak=live; peak_t=t; peak_at_o=lo; }
        if(lo>peako) peako=lo;
    }
    /* per-key pass */
    uint32_t*sz=malloc(distinct*4),*tt=malloc(distinct*4); uint64_t k=0,wss=0,span_keys=0,span_ge_half=0;
    for(uint64_t i=0;i<cap;i++) if(T[i].used){
        sz[k]=T[i].size; tt[k]=T[i].ttl; k++; wss+=T[i].size;
        if(T[i].ttl && (uint64_t)(T[i].last_s-T[i].first_s) >= T[i].ttl) span_keys++;
    }
    qsort(sz,distinct,4,cmpu32); qsort(tt,distinct,4,cmpu32);
    const double qs[4]={0.25,0.5,0.75,0.99};
    printf("label=%s records=%" PRIu64 " maxs=%" PRIu64 " badcmd=%" PRIu64 " subsec_ts=%" PRIu64 " nonmono=%" PRIu64 " beyond=%" PRIu64 "\n",lab,n,maxs,badcmd,subsec,nonmono,beyond);
    printf("distinct=%" PRIu64 " size_mismatch_recs=%" PRIu64 " ttl_mismatch_recs=%" PRIu64 " ttl0_records=%" PRIu64 " never_keys=%" PRIu64 " never_bytes=%" PRIu64 "\n",distinct,size_mis,ttl_mis,ttl0_recs,never_keys,never_bytes);
    printf("WSS_bytes=%" PRIu64 " WSS_GiB=%.4f mean_object=%.2f sum_req=%" PRIu64 " mean_per_request=%.2f\n",wss,wss/1073741824.0,(double)wss/distinct,sumreq,(double)sumreq/n);
    printf("pct floor(q*(n-1)):"); for(int i=0;i<4;i++) printf(" p%g=%u",qs[i]*100,sz[(uint64_t)(qs[i]*(distinct-1))]); printf("\n");
    printf("pct binwss ceil(q*n)-1:"); for(int i=0;i<4;i++){ long double t=qs[i]*(long double)distinct; uint64_t r=(uint64_t)t; if((long double)r<t) r++; if(!r) r=1; printf(" p%g=%u",qs[i]*100,sz[r-1]); } printf("\n");
    printf("set_ratio_infinite=%.6f fills_ttl=%" PRIu64 " set_ratio_ttl=%.6f fills_ttl_inclusive_boundary=%" PRIu64 " ratio=%.6f max_fills_one_key=%u\n",
        (double)distinct/n,fills,(double)fills/n,fills2,(double)fills2/n,maxnfill);
    printf("paper_convention_infinite=%.4f:%.4f paper_convention_ttl=%.4f:%.4f\n",1-(double)distinct/n,(double)distinct/n,1-(double)fills/n,(double)fills/n);
    printf("peak_live_bytes=%" PRId64 " peak_live_GiB=%.4f peak_at_s=%" PRIu64 " objects_at_peak=%" PRId64 " peak_live_objects=%" PRId64 " live_end_GiB=%.4f live_end_objs=%" PRId64 " time_avg_live_GiB=%.4f\n",
        peak,peak/1073741824.0,peak_t,peak_at_o,peako,live/1073741824.0,lo,(double)(area/(maxs+1))/1073741824.0);
    printf("keys_with_read_span_ge_ttl=%" PRIu64 " (fills==distinct iff 0)\n",span_keys);
    printf("ttl values (per key, runs >=0.1%% of keys):");
    for(uint64_t i=0;i<distinct;){ uint64_t j=i; while(j<distinct&&tt[j]==tt[i]) j++; if((j-i)*1000>=distinct) printf(" %u:%" PRIu64,tt[i],j-i); i=j; }
    printf(" min=%u max=%u\n",tt[0],tt[distinct-1]);
    return 0;
}
