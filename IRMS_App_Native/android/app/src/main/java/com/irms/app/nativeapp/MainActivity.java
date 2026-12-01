package com.irms.app.nativeapp;

import android.Manifest;
import android.app.NativeActivity;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothManager;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.location.LocationManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Process;
import android.provider.Settings;
import android.system.ErrnoException;
import android.system.Os;
import android.view.WindowManager;

import java.lang.ref.WeakReference;
import java.util.ArrayList;
import java.util.List;

/** Host of the native (Rust + Slint) program: permissions and the few things only Java can do. */
public class MainActivity extends NativeActivity {
    static {
        // Runs JNI_OnLoad with the app's class loader current, which Bluetooth setup needs.
        // NativeActivity then opens the same library for android_main.
        System.loadLibrary("irms_android");
    }

    private static volatile WeakReference<MainActivity> current = new WeakReference<>(null);

    /**
     * Called from native code before every scan or connect: 0 ready, 1 nearby-devices permission
     * missing (asks again), 2 Bluetooth off, 3 location permission missing (Android 11 and older,
     * asks again), 4 location services off (Android 11 and older: a scan would find nothing).
     */
    public static int bluetoothState() {
        MainActivity activity = current.get();
        boolean needsLocation = Build.VERSION.SDK_INT < Build.VERSION_CODES.S;
        if (activity == null) return needsLocation ? 3 : 1;
        if (!activity.missingBlePermissions().isEmpty()) {
            activity.runOnUiThread(activity::requestBlePermissions);
            return needsLocation ? 3 : 1;
        }
        BluetoothManager manager = activity.getSystemService(BluetoothManager.class);
        BluetoothAdapter adapter = manager == null ? null : manager.getAdapter();
        if (adapter == null || !adapter.isEnabled()) return 2;
        return needsLocation && !activity.locationEnabled() ? 4 : 0;
    }

    @SuppressWarnings("deprecation")
    private boolean locationEnabled() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            LocationManager location = getSystemService(LocationManager.class);
            return location != null && location.isLocationEnabled();
        }
        return Settings.Secure.getInt(getContentResolver(), Settings.Secure.LOCATION_MODE,
                Settings.Secure.LOCATION_MODE_OFF) != Settings.Secure.LOCATION_MODE_OFF;
    }

    /**
     * The native program can start only once per process and ends the process with its activity.
     * When Android rebuilds the activity (a configuration change the manifest cannot claim, such as
     * a system theme overlay), another process therefore starts the app again.
     */
    @Override
    protected void onDestroy() {
        if (isChangingConfigurations()) {
            startActivity(new Intent(this, RestartActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    .putExtra(RestartActivity.OLD_PROCESS, Process.myPid()));
        }
        super.onDestroy();
    }

    @Override
    protected void onCreate(Bundle state) {
        current = new WeakReference<>(this);
        passDeveloperArguments();
        super.onCreate(state);
        // The wearer watches the screen while exercising and does not touch it.
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        requestBlePermissions();
    }

    /** Back with nothing left to close: leave the app running (a session may be recording). */
    @Override
    public void finish() {
        moveTaskToBack(true);
    }

    /** Debug builds only: `adb shell am start ... --es irms_args "--simulate --view 2"`. */
    private void passDeveloperArguments() {
        if ((getApplicationInfo().flags & ApplicationInfo.FLAG_DEBUGGABLE) == 0) return;
        String args = getIntent() == null ? null : getIntent().getStringExtra("irms_args");
        if (args == null) return;
        try {
            Os.setenv("IRMS_ARGS", args, true);
        } catch (ErrnoException ignored) {
            // The app then starts without the developer switches.
        }
    }

    private List<String> missingBlePermissions() {
        String[] wanted = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                ? new String[] {Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT}
                : new String[] {Manifest.permission.ACCESS_FINE_LOCATION};
        List<String> missing = new ArrayList<>();
        for (String permission : wanted) {
            if (checkSelfPermission(permission) != PackageManager.PERMISSION_GRANTED) missing.add(permission);
        }
        return missing;
    }

    private void requestBlePermissions() {
        List<String> missing = missingBlePermissions();
        if (!missing.isEmpty()) requestPermissions(missing.toArray(new String[0]), 1001);
    }
}
