// SPDX-License-Identifier: GPL-3.0-or-later
// Built only for the standalone test with the VitaSDK sample console.
#include "debugScreen.c"
#include <math.h>

int room_init(void) {
    int result = psvDebugScreenInit();
    if (result < 0) return result;
    psvDebugScreenPrintf("\033[2;4HNEW VITAS    /    PHYSICS ROOM    /    6 SECOND AUTO TEST"
                         "\033[5;4HCONTACT + MISSED UPDATES                                      FREE FALL");
    return 0;
}

static void dot(int x, int y, int r, uint32_t color) {
    if (x < r || x >= 960-r || y < 100+r || y >= 480-r) return;
    for (int j=-r; j<=r; ++j)
        for (int i=-r; i<=r; ++i)
            ((uint32_t*)base)[(y+j)*960+x+i]=color;
}

void room_draw(const float *p, int frame, int status, float ms) {
    sceDisplayWaitVblankStart();
    for (int y=100; y<480; ++y) {
        uint32_t *row=(uint32_t*)base+y*960;
        uint32_t c=y>=456 ? 0xff544837 : (y%40==16 ? 0xff362b22 : 0xff211912);
        for (int x=0; x<960; ++x) row[x]=c;
    }
    int x[7],y[7];
    for (int i=0; i<7; ++i) {
        x[i]=480+(int)fmaxf(-500,fminf(500,2*p[2*i]));
        y[i]=456-(int)fmaxf(-500,fminf(500,2*p[2*i+1]));
        if (i>0 && i<6)
            for (int j=0; j<80; ++j)
                dot(x[0]+(x[i]-x[0])*j/80,y[0]+(y[i]-y[0])*j/80,4,0xffb99545);
        dot(x[i],y[i],i==6?19:9,i==6?0xff609fff:0xffe6ec85);
    }
    psvDebugScreenPrintf("\033[4;4H%-8s    FRAME %3d / 180     PEAK PHYSICS %6.2f ms     ",
                         status==0?"RUNNING":status>0?"PASS":"FAIL",frame,ms);
    sceDisplayWaitVblankStart();
}
