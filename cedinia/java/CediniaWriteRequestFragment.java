// CediniaWriteRequestFragment.java
// Headless Fragment that hosts the system "allow this app to modify media files?"
// consent dialog produced by MediaStore.createWriteRequest() (API 30+), and the
// API 29 equivalent based on RecoverableSecurityException.getUserAction().
//
// Why a Fragment: Cedinia runs on a plain android.app.NativeActivity which does not
// override onActivityResult, and startIntentSenderForResult() must be called with an
// Activity result callback.  A headless Fragment gets its own onActivityResult
// dispatched by the Activity framework, exactly like CediniaPickerFragment does for
// ACTION_OPEN_DOCUMENT_TREE.
//
// The result is forwarded to CediniaFilePicker.handleWriteRequestResult(...), which
// resumes the interrupted move batch.

import android.app.Activity;
import android.app.Fragment;
import android.app.PendingIntent;
import android.content.Intent;
import android.content.IntentSender;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.MediaStore;
import android.util.Log;

import java.util.ArrayList;

public class CediniaWriteRequestFragment extends Fragment {
    private static final String TAG = "CediniaWriteReqFrag";

    /** Request code shared with CediniaFilePicker. */
    static final int REQ_WRITE_REQUEST = 0x4345_0004;

    private static final String FRAG_TAG = "cedinia_write_request";

    private ArrayList<Uri> mUris = new ArrayList<Uri>();
    /** Fallback sender for API 29 (from RecoverableSecurityException.getUserAction()). */
    private IntentSender mFallbackSender = null;

    private boolean mLaunched;

    /**
     * Attach the headless fragment and show the MediaStore write consent dialog.
     *
     * @param activity       host activity
     * @param uris           MediaStore item URIs that need write access
     * @param fallbackSender IntentSender from RecoverableSecurityException.getUserAction(),
     *                       used on API 29 where MediaStore.createWriteRequest() does not exist
     */
    static void launch(final Activity activity, final ArrayList<Uri> uris, final IntentSender fallbackSender) {
        if (activity == null) {
            Log.e(TAG, "launch: activity is null");
            return;
        }
        final CediniaWriteRequestFragment frag = new CediniaWriteRequestFragment();
        frag.mUris = (uris != null) ? uris : new ArrayList<Uri>();
        frag.mFallbackSender = fallbackSender;
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    android.app.FragmentManager fm = activity.getFragmentManager();
                    android.app.FragmentTransaction tx = fm.beginTransaction();
                    Fragment existing = fm.findFragmentByTag(FRAG_TAG);
                    if (existing != null) {
                        Log.i(TAG, "launch: removing stale write-request fragment");
                        tx.remove(existing);
                    }
                    tx.add(frag, FRAG_TAG).commitAllowingStateLoss();
                } catch (Exception e) {
                    Log.e(TAG, "launch: fragment commit failed: " + e);
                    CediniaFilePicker.handleWriteRequestResult(activity, REQ_WRITE_REQUEST, Activity.RESULT_CANCELED, null);
                }
            }
        });
    }

    @Override
    public void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (savedInstanceState != null) {
            // Restored after the activity was recreated while the dialog was open:
            // never silently retry, just report a cancel so the batch unwinds.
            Log.i(TAG, "onCreate: restored from saved state, reporting cancel");
            reportCancel();
        }
    }

    @Override
    public void onStart() {
        super.onStart();
        if (mLaunched) {
            return;
        }
        mLaunched = true;

        Activity activity = getActivity();
        if (activity == null) {
            Log.e(TAG, "onStart: no activity attached");
            return;
        }

        IntentSender sender = null;
        if (Build.VERSION.SDK_INT >= 30) {
            try {
                PendingIntent pi = MediaStore.createWriteRequest(activity.getContentResolver(), mUris);
                sender = pi.getIntentSender();
                Log.i(TAG, "onStart: MediaStore.createWriteRequest for " + mUris.size() + " uri(s)");
            } catch (Exception e) {
                Log.w(TAG, "onStart: createWriteRequest failed: " + e);
                sender = null;
            }
        }
        if (sender == null) {
            sender = mFallbackSender;
        }
        if (sender == null) {
            Log.w(TAG, "onStart: no IntentSender available - reporting cancel");
            reportCancel();
            return;
        }
        try {
            startIntentSenderForResult(sender, REQ_WRITE_REQUEST, null, 0, 0, 0, null);
        } catch (Exception e) {
            Log.e(TAG, "onStart: startIntentSenderForResult failed: " + e);
            reportCancel();
        }
    }

    @Override
    public void onActivityResult(int requestCode, int resultCode, Intent data) {
        Log.i(TAG, "onActivityResult: req=0x" + Integer.toHexString(requestCode) + " result=" + resultCode);
        if (requestCode == REQ_WRITE_REQUEST) {
            Activity act = getActivity();
            if (act != null) {
                CediniaFilePicker.handleWriteRequestResult(act, requestCode, resultCode, data);
            }
            detachSelf();
        }
    }

    private void reportCancel() {
        Activity act = getActivity();
        if (act != null) {
            CediniaFilePicker.handleWriteRequestResult(act, REQ_WRITE_REQUEST, Activity.RESULT_CANCELED, null);
        }
        detachSelf();
    }

    private void detachSelf() {
        try {
            getFragmentManager().beginTransaction().remove(this).commitAllowingStateLoss();
        } catch (Exception e) {
            Log.e(TAG, "detachSelf: failed: " + e);
        }
    }
}
