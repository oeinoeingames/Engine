// Exercise the actual Switch storage implementation in an isolated directory.
#include "../platform/switch/storage.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static void write_file(const char *path, const char *contents) {
    FILE *file = fopen(path,"wb");
    assert(file && fwrite(contents,1,strlen(contents),file) == strlen(contents));
    assert(fclose(file) == 0);
}
int main(void) {
    assert(mkdir("sdmc:",0700)==0 && mkdir("romfs:",0700)==0);
    uint8_t data[64] = {0};
    const uint8_t original[]="original";
    const uint8_t replacement[]="second";
    engine_save_select(0);
    assert(!engine_record_mode() && !engine_check_mode());
    assert(engine_save_read(data,sizeof data)==0);
    assert(engine_save_write(original,sizeof original)==0);
    assert(engine_save_read(data,1)<0);
    assert(engine_save_read(data,sizeof data)==sizeof original && !memcmp(data,original,sizeof original));
    assert(!rename("sdmc:/switch/night-relay.save","sdmc:/switch/night-relay.save.bak"));
    assert(engine_save_read(data,sizeof data)==sizeof original);
    assert(engine_save_write(replacement,sizeof replacement)==0);
    assert(engine_save_read(data,sizeof data)==sizeof replacement);
    assert(engine_record_write(data,6,0)<0);
    write_file("sdmc:/switch/night-relay.record","0\n");
    assert(!engine_record_mode());
    write_file("sdmc:/switch/night-relay.record","1\r\n");
    assert(engine_record_mode() && engine_record_write(data,6,0)==0 && engine_record_write(data,6,1)==0);
    assert(!access("sdmc:/switch/night-relay-2d-input.json",F_OK));
    assert(!access("sdmc:/switch/night-relay-3d-input.json",F_OK));
    engine_save_select(42);
    assert(!engine_record_mode() && !engine_save_read(data,sizeof data));
    assert(engine_save_write(original,sizeof original)==0);
    assert(!access("sdmc:/switch/relay-000000000000002a.save",F_OK));
    engine_save_select(0);
    const char *capture = "sdmc:/switch/night-relay-3d.capture";
    write_file(capture,"412\n");
    assert(engine_capture_frame(1)==-1 && engine_capture_write(data,6,1,412)<0);
    write_file("romfs:/check","1\n");
    assert(engine_capture_frame(0)==-1 && engine_capture_frame(1)==412);
    assert(engine_capture_write(data,6,1,411)<0 && engine_capture_write(data,6,0,412)<0);
    assert(engine_capture_write(data,6,1,412)==0);
    assert(!access("sdmc:/switch/night-relay-3d.ram",F_OK));
    write_file(capture,"0\r\n");
    assert(engine_capture_frame(1)==0);
    write_file(capture,"4095\r\n");
    assert(engine_capture_frame(1)==4095);
    write_file(capture,"4096");
    assert(engine_capture_frame(1)==-2);
    write_file(capture,"-1");
    assert(engine_capture_frame(1)==-2);
    write_file(capture,"1\n2");
    assert(engine_capture_frame(1)==-2);
    assert(unlink(capture)==0);
    assert(engine_capture_write(data,6,1,412)<0);
    assert(engine_check_mode() && !engine_record_mode());
    assert(engine_record_write(data,6,1)<0);
    assert(engine_metrics_write(data,6,1)==0);
    assert(!access("sdmc:/switch/night-relay-3d.json",F_OK));
    write_file("romfs:/game.pak","0123456789");
    assert(engine_asset_read(NULL,0)==10);
    assert(engine_asset_at(3,data,4)==0 && !memcmp(data,"3456",4));
    assert(engine_asset_at(3,data,10)<0 && engine_asset_at(UINT64_MAX,data,1)<0);
    engine_assets_close();
    assert(engine_asset_at(0,data,3)==0 && !memcmp(data,"012",3));
    engine_assets_close();
    assert(engine_store_write("demo",0,original,sizeof original)==0);
    assert(engine_store_write("demo",1,replacement,sizeof replacement)==0);
    assert(engine_store_write("bad/path",0,original,sizeof original)<0);
    assert(engine_store_read("demo",3,data,sizeof data)<0);
    assert(engine_store_read("demo",1,NULL,0)==sizeof replacement);
    assert(engine_store_read("demo",0,data,sizeof data)==sizeof original);
    assert(!memcmp(data,original,sizeof original));
    assert(!engine_store_read("other",0,data,sizeof data));
    assert(engine_profile_write(data,3,0)==0);
    assert(!access("sdmc:/switch/night-relay-2d.profile.json",F_OK));
    puts("Switch storage paths, save recovery and opt-in recording passed on a local filesystem");
    return 0;
}
