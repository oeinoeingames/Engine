/* Execute the actual freestanding game.a under Linux AArch64. This exercises
 * Rust/Zig/allocator/clock/save boundaries. libnx and the GPU are not emulated. */
#include "engine_host.h"
#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "arm_inputs.h"

static const char *pack_file;
static uint8_t save[512];
static uint32_t saved;
static int stage;
static int writes, benchmark, report_count, record_count;
static uint64_t simulated_time;
void engine_switch_timing(uint64_t *span, uint64_t *p95, uint64_t *p99,
                          uint64_t *mean, uint64_t *max) {
    /* Never fabricate device metrics on the substitute host. */
    *span=*p95=*p99=*mean=*max=0;
}
uint64_t engine_peak_heap_bytes(void) {return 16u*1024u*1024u;}
void engine_memory_sample(uint64_t *physical,uint64_t *available,uint64_t *footprint) {
    *physical=128u*1024u*1024u;
    *footprint=engine_peak_heap_bytes();
    *available=*physical-*footprint;
}
void engine_save_select(uint64_t slot) { assert(slot == 0); }
int32_t engine_save_write(const uint8_t *bytes,uint32_t count) {
    assert(count < sizeof save);
    memcpy(save,bytes,count);
    saved=count;
    save[saved]=0;
    writes++;
    return 0;
}
int32_t engine_save_read(uint8_t *bytes,uint32_t count) {
    assert(saved <= count);
    memcpy(bytes,save,saved);
    return (int32_t)saved;
}
static uint8_t banks[2][1024];
static uint32_t lengths[2];
int32_t engine_store_read(const char *name,uint32_t bank,uint8_t *data,uint32_t cap) {
    assert(!strcmp(name,"night-relay") && bank<2 && !benchmark);
    if(data){assert(cap>=lengths[bank]);memcpy(data,banks[bank],lengths[bank]);}
    return lengths[bank];
}
int32_t engine_store_write(const char *name,uint32_t bank,const uint8_t *data,uint32_t n) {
    assert(!strcmp(name,"night-relay") && bank<2 && !benchmark && n<1024 && n>39);
    assert(!memcmp(data,"RELAYKV1",8) && !memcmp(data+26,"score",5));
    memcpy(banks[bank],data,n);lengths[bank]=n;
    return engine_save_write(data+31,n-39);
}
int32_t engine_asset_read(uint8_t *bytes,uint32_t count) {
    FILE *file=fopen(pack_file,"rb");
    assert(file);
    assert(fseek(file,0,SEEK_END)==0);
    long n=ftell(file);
    rewind(file);
    assert(n>0);
    if (bytes) {
        assert((uint32_t)n<=count);
        assert(fread(bytes,1,n,file)==(size_t)n);
    }
    fclose(file);
    return (int32_t)n;
}
uint64_t engine_heap_budget(void) {return 128u*1024u*1024u;}
static uint64_t ns(uint64_t sample) {return (sample*1000000000ULL+24000)/48000;}
int32_t engine_host_run(const EngineApp *app,const EngineOptions *options,EngineStats *stats) {
    assert(app && app->abi==ENGINE_ABI && app->size==sizeof(*app));
    assert(options && stats);
    float buffer[2*800];
    uint32_t next=0;
    unsigned long long vertices=0;
    double energy=0;
    for (uint64_t t=0;t<=duration+800;t+=800) {
        simulated_time=ns(t);
        if(t>duration && !benchmark) break;
        EngineEvent events[ENGINE_MAX_INPUTS];
        uint32_t n=0;
        if (t==0 && stage && !benchmark) events[n++]=(EngineEvent){0,ENGINE_TOGGLE_STAGE,1};
        if (t==192000 && stage && !benchmark) events[n++]=(EngineEvent){ns(t),ENGINE_TOGGLE_WALL,1};
        while (!benchmark && next<input_count && inputs[next][0]<=t) {
            assert(n<ENGINE_MAX_INPUTS);
            events[n++]=(EngineEvent){ns(inputs[next][0]),inputs[next][1],1};
            next++;
        }
        EngineFrame frame={0};
        int result=app->update(app->game,ns(t),events,n,1,&frame);
        if (t>duration) {assert(result==0); break;}
        assert(result==1 && !frame.rgba && frame.quads && frame.width==1280 && frame.height==720);
        assert(frame.quad_count>0 || !frame.scene.vertex_count);
        assert((frame.scene.vertex_count>0)==stage);
        if(stage){
            assert(frame.scene.vertices && frame.scene.vertex_count%3==0 && frame.scene.shadow_size>0);
            assert(isfinite(frame.scene.vertices[0].position[0]));
            assert(frame.surface_width==128 && frame.surface_height==128 && frame.surface_key);
            assert(frame.surface_color && frame.surface_normal);
            assert(frame.scene.points[0].intensity>0.0f);
        } else {
            assert(!frame.surface_key && !frame.surface_color && !frame.surface_normal);
        }
        vertices+=frame.scene.vertex_count;
        for(int i=0;i<800;){
            int count=i+128<=800?128:800-i;
            app->mix(app->audio,buffer+2*i,count,ns(t+i));
            i+=count;
        }
        for(int j=0;j<1600;j++){
            assert(isfinite(buffer[j]) && fabsf(buffer[j])<=1.0f);
            energy+=(double)buffer[j]*buffer[j];
        }
        if (benchmark && options->samples && stats->frames<options->sample_capacity){
            EngineSample *row=options->samples+stats->frames;
            row->start_ns=simulated_time;
            row->vertices=frame.scene.vertex_count;
            row->audio_frames=800;
            stats->profile_count++;
        }
        stats->frames++;
        stats->audio_frames+=800;
    }
    assert((benchmark || next==input_count) && energy>100);
    printf("ARM game.a %s: frames=%llu vertices=%llu energy=%.3f save=%s\n",stage?"3D":"2D",
           (unsigned long long)stats->frames,vertices,energy,save);
    return 0;
}
int main(int argc,char **argv) {
    assert(argc==2 || argc==3);
    pack_file=argv[1];
    for(stage=0;stage<=1;stage++){
        assert(engine_main(0,NULL)==0);
        assert(saved && strstr((char*)save,"\"best\":98000"));
        assert(record_count==stage+1);
        assert(writes==1); /* best survives process entry and is not rewritten on a tie */
    }
    benchmark=1;
    for(stage=0;stage<argc-1;stage++){
        pack_file=argv[1+stage];
        simulated_time=0;
        assert(engine_main(0,NULL)==0);
        assert(report_count==stage+1 && writes==1 && record_count==2);
    }
    return 0;
}

uint32_t engine_overlay_mode(void) { return 0; }
uint32_t engine_check_mode(void){return (uint32_t)benchmark;}
int32_t engine_metrics_write(const uint8_t *data,uint32_t count,uint32_t mode){
    assert(mode==(uint32_t)stage && count<4096);
    char json[4096];
    memcpy(json,data,count);
    json[count]=0;
    assert(strstr(json,"\"complete\":true") && strstr(json,"\"score\":98000"));
    assert(strstr(json,"\"music_underruns\":0") && strstr(json,"\"rejected_commands\":0"));
    assert(strstr(json,stage?"\"profile\":\"spatial\"":"\"profile\":\"rhythm\""));
    assert(strstr(json,stage?"\"wall\":true":"\"wall\":false"));
    ++report_count;
    printf("ARM measurement path %s OK (test host)\n",stage?"3D":"2D");
    return 0;
}
int32_t engine_capture_frame(uint32_t mode) {
    assert(benchmark && mode==(uint32_t)stage);
    return 412;
}
int32_t engine_capture_write(const uint8_t *data,uint32_t count,uint32_t mode,uint32_t frame) {
    assert(benchmark && mode==(uint32_t)stage && frame==412 && count>4096);
    assert(!memcmp(data,"RELAYPK1",8));
    FILE *out=fopen(stage?"build-arm/captured-3d.ram":"build-arm/captured-2d.ram","wb");
    assert(out && fwrite(data,1,count,out)==count && !fclose(out));
    return 0;
}
int32_t engine_profile_write(const uint8_t *data,uint32_t count,uint32_t mode){
    assert(benchmark && mode==(uint32_t)stage && count>4096);
    char *copy=malloc(count+1);
    assert(copy); memcpy(copy,data,count);copy[count]=0;
    assert(strstr(copy,"\"backend\":\"deko3d\"") && strstr(copy,"\"samples\":[{") && strstr(copy,"\"details\":[{"));
    assert(strstr(copy,"\"inspection_frame\":412") && strstr(copy,"\"dump_id\":\""));
    FILE *out=fopen(stage?"build-arm/trace-3d.profile.json":"build-arm/trace-2d.profile.json","wb");
    assert(out && fwrite(data,1,count,out)==count && !fclose(out));
    free(copy);return 0;
}
uint32_t engine_min_render_height(void){return 720;}
uint64_t engine_ticks_ns(void){return simulated_time;}
int32_t engine_asset_at(uint64_t offset,uint8_t *data,uint32_t n){
    FILE *file=fopen(pack_file,"rb");
    assert(file && fseek(file,(long)offset,SEEK_SET)==0);
    assert(fread(data,1,n,file)==n);
    fclose(file);
    return 0;
}

uint32_t engine_record_mode(void) { return !benchmark; }
int32_t engine_record_write(const uint8_t *data, uint32_t count, uint32_t initial_stage) {
    // Both interactive fixtures start from the same 2D pack. The second one
    // switches stage using a recorded input on the first frame.
    assert(!benchmark && initial_stage == 0 && count > 0);
    FILE *file = fopen(stage ? "build-arm/captured-3d.json" : "build-arm/captured-2d.json", "wb");
    assert(file && fwrite(data,1,count,file) == count && fclose(file) == 0);
    record_count++;
    return 0;
}
