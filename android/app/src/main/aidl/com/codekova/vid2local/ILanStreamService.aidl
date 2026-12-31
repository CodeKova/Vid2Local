package com.codekova.vid2local;

import android.os.ParcelFileDescriptor;

interface ILanStreamService {
    String startServer(int portStart, int portEnd);
    String loadMedia(in ParcelFileDescriptor videoPfd, String fileName, in ParcelFileDescriptor subPfd, String subFileName);
    int unloadMedia();
    int stopServer();
    String pollTelemetrySnapshot(long sinceSeq);
    int recordAndroidEvent(String code, String level, String detail);
    String getActiveLanUrl();
    void onUiForeground();
}
