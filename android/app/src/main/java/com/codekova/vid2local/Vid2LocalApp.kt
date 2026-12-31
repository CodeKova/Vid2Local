package com.codekova.vid2local

import android.app.Application

class Vid2LocalApp : Application() {
    override fun onCreate() {
        super.onCreate()
        CrashReporter.installDefaultHandler(this)
    }
}
