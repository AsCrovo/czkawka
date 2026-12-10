// CediniaPickerFragment.java
// Headless Fragment used to launch the SAF folder picker (ACTION_OPEN_DOCUMENT_TREE)
// from a plain NativeActivity context.
//
// A Fragment's startActivityForResult + onActivityResult lifecycle is correctly
// dispatched by the Activity framework even when the host Activity does NOT override
// onActivityResult - so this avoids requiring CediniaActivity as the manifest activity.

import android.app.Activity;
import android.app.Fragment;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.DocumentsContract;
import android.util.Log;

public class CediniaPickerFragment extends Fragment {
    private static final String TAG = "CediniaPickerFrag";

    // Request codes distinct from those in CediniaFilePicker to avoid collisions.
    private static final int REQ_INCLUDE = 0x4345_0006;
    private static final int REQ_EXCLUDE = 0x4345_0007;
    // Move destination folder. Kept separate so a move target can never be
    // reported as a scan directory.
    private static final int REQ_MOVE_TARGET = 0x4345_0008;

    /**
     * Attach a headless picker fragment to the activity.
     * The SAF UI is launched in the fragment's onStart().
     * @param startPath  filesystem path to open the picker at (e.g. "/storage/XXXX-XXXX"),
     *                   or empty string / null to use the picker's default location.
     */
    static void launch(final Activity activity, final boolean isInclude, final String startPath) {
        Log.i(TAG, "launch: isInclude=" + isInclude + " startPath='" + startPath + "'");
        final CediniaPickerFragment frag = new CediniaPickerFragment();
        frag.mRequestCode = isInclude ? REQ_INCLUDE : REQ_EXCLUDE;
        frag.mStartPath = (startPath != null) ? startPath : "";
        final String tag = "cedinia_picker_" + (isInclude ? "inc" : "exc");
        // Run on the UI thread in case we are called from a background thread.
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    android.app.FragmentManager fm = activity.getFragmentManager();
                    android.app.FragmentTransaction tx = fm.beginTransaction();
                    // Remove any stale picker fragment left over from a previous attempt
                    // (e.g. after the activity was recreated while the picker was open).
                    Fragment existing = fm.findFragmentByTag(tag);
                    if (existing != null) {
                        Log.i(TAG, "launch: removing stale fragment with tag " + tag);
                        tx.remove(existing);
                    }
                    tx.add(frag, tag).commitAllowingStateLoss();
                } catch (Exception e) {
                    Log.e(TAG, "launch: fragment commit failed: " + e);
                }
            }
        });
    }

    /**
     * Attach a headless picker fragment that asks the user for a move destination.
     * The result is delivered through {@link CediniaFilePicker#onMoveTargetPicked}.
     */
    static void launchForMoveTarget(final Activity activity, final String startPath) {
        if (activity == null) {
            CediniaFilePicker.onMoveTargetPicked("");
            return;
        }
        Log.i(TAG, "launchForMoveTarget: startPath='" + startPath + "'");
        final CediniaPickerFragment frag = new CediniaPickerFragment();
        frag.mRequestCode = REQ_MOVE_TARGET;
        frag.mStartPath = (startPath != null) ? startPath : "";
        final String tag = "cedinia_picker_move";
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    android.app.FragmentManager fm = activity.getFragmentManager();
                    android.app.FragmentTransaction tx = fm.beginTransaction();
                    Fragment existing = fm.findFragmentByTag(tag);
                    if (existing != null) {
                        Log.i(TAG, "launchForMoveTarget: removing stale fragment with tag " + tag);
                        tx.remove(existing);
                    }
                    tx.add(frag, tag).commitAllowingStateLoss();
                } catch (Exception e) {
                    Log.e(TAG, "launchForMoveTarget: fragment commit failed: " + e
                            + ", falling back to the text dialog");
                    CediniaFilePicker.showMoveTargetPathDialog(activity, frag.mStartPath);
                }
            }
        });
    }

    private int mRequestCode = REQ_INCLUDE;
    private String mStartPath = "";
    /** Guard so the SAF intent is only fired once even if onStart() is re-entered. */
    private boolean mPickerLaunched;

    @Override
    public void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (savedInstanceState != null) {
            // This fragment is being restored after the activity was recreated
            // (e.g. the user backgrounded the app while the picker was open).
            // Do not relaunch the picker automatically – the user will tap the
            // button again to start a fresh pick.
            Log.i(TAG, "onCreate: restored from saved state, detaching immediately");
            detachSelf();
        }
    }

    @Override
    public void onStart() {
        super.onStart();
        if (!mPickerLaunched) {
            mPickerLaunched = true;
            Log.i(TAG, "onStart: starting ACTION_OPEN_DOCUMENT_TREE, requestCode=0x"
                    + Integer.toHexString(mRequestCode));
            try {
                Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
                intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                        | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
                // Open the picker at the requested volume path (API 26+).
                if (Build.VERSION.SDK_INT >= 26 && mStartPath != null && !mStartPath.isEmpty()) {
                    Uri initialUri = buildInitialUri(mStartPath);
                    if (initialUri != null) {
                        Log.d(TAG, "onStart: setting EXTRA_INITIAL_URI=" + initialUri);
                        intent.putExtra(DocumentsContract.EXTRA_INITIAL_URI, initialUri);
                    }
                }
                startActivityForResult(intent, mRequestCode);
            } catch (Exception e) {
                Log.e(TAG, "onStart: startActivityForResult failed: " + e);
                Activity act = getActivity();
                detachSelf();
                if (mRequestCode == REQ_MOVE_TARGET) {
                    // Never leave the move sheet silently dead - offer the dialog.
                    if (act != null) {
                        CediniaFilePicker.showMoveTargetPathDialog(act, mStartPath);
                    } else {
                        CediniaFilePicker.onMoveTargetPicked("");
                    }
                }
            }
        }
    }

    @Override
    public void onActivityResult(int requestCode, int resultCode, Intent data) {
        Log.i(TAG, "onActivityResult: req=0x" + Integer.toHexString(requestCode)
                + " result=" + resultCode);
        if (requestCode == REQ_MOVE_TARGET) {
            if (resultCode == Activity.RESULT_OK && data != null && data.getData() != null) {
                Uri treeUri = data.getData();
                Activity act = getActivity();
                if (act != null) {
                    CediniaFilePicker.persistPermission(act, treeUri);
                }
                String raw = CediniaFilePicker.resolveTreeUriToPath(treeUri);
                // A tree that cannot be mapped to a local path stays as a raw
                // content:// string; canonicalPrimaryPath passes it through
                // untouched so the Rust side can report a clear error.
                String path = CediniaFilePicker.canonicalPrimaryPath(raw);
                Log.i(TAG, "onActivityResult: move target path='" + path + "'");
                CediniaFilePicker.onMoveTargetPicked(path);
            } else {
                Log.i(TAG, "onActivityResult: move target cancelled (resultCode=" + resultCode + ")");
                CediniaFilePicker.onMoveTargetPicked("");
            }
            detachSelf();
            return;
        }
        if (requestCode == REQ_INCLUDE || requestCode == REQ_EXCLUDE) {
            if (resultCode == Activity.RESULT_OK && data != null) {
                Uri treeUri = data.getData();
                if (treeUri != null) {
                    Activity act = getActivity();
                    if (act != null) {
                        CediniaFilePicker.persistPermission(act, treeUri);
                    }
                    String path = CediniaFilePicker.resolveTreeUriToPath(treeUri);
                    boolean isInclude = (requestCode == REQ_INCLUDE);
                    Log.i(TAG, "onActivityResult: resolved path='" + path
                            + "' isInclude=" + isInclude);
                    CediniaFilePicker.onDirectoryPicked(path, isInclude);
                } else {
                    Log.w(TAG, "onActivityResult: treeUri is null");
                }
            } else {
                Log.i(TAG, "onActivityResult: user cancelled (resultCode=" + resultCode + ")");
            }
            detachSelf();
        }
    }

    /**
     * Convert a filesystem path (e.g. "/storage/emulated/0/DCIM" or "/storage/XXXX-XXXX")
     * to a SAF tree URI suitable for DocumentsContract.EXTRA_INITIAL_URI.
     * Returns null if the path cannot be mapped.
     */
    private static Uri buildInitialUri(String path) {
        try {
            String p = path.trim().replace('\\', '/');
            // A trailing slash makes the document ID end with ':' + '/' below.
            while (p.length() > 1 && p.endsWith("/")) {
                p = p.substring(0, p.length() - 1);
            }
            String docId;
            if (p.equals("/storage/emulated/0") || p.startsWith("/storage/emulated/0/")) {
                String sub = p.substring("/storage/emulated/0".length());
                if (sub.startsWith("/")) sub = sub.substring(1);
                docId = sub.isEmpty() ? "primary:" : "primary:" + sub;
            } else if (p.equals("/sdcard") || p.startsWith("/sdcard/")) {
                String sub = p.equals("/sdcard") ? "" : p.substring("/sdcard/".length());
                docId = sub.isEmpty() ? "primary:" : "primary:" + sub;
            } else if (p.equals("/storage/self/primary") || p.startsWith("/storage/self/primary/")) {
                String sub = p.substring("/storage/self/primary".length());
                if (sub.startsWith("/")) sub = sub.substring(1);
                docId = sub.isEmpty() ? "primary:" : "primary:" + sub;
            } else if (p.startsWith("/storage/")) {
                String rest = p.substring("/storage/".length());
                int slash = rest.indexOf('/');
                if (slash < 0) {
                    docId = rest + ":";
                } else {
                    docId = rest.substring(0, slash) + ":" + rest.substring(slash + 1);
                }
            } else {
                Log.d(TAG, "buildInitialUri: unrecognised path, skipping: " + p);
                return null;
            }
            Uri uri = DocumentsContract.buildDocumentUri(
                    "com.android.externalstorage.documents", docId);
            Log.d(TAG, "buildInitialUri: path='" + p + "' → docId='" + docId + "' uri=" + uri);
            return uri;
        } catch (Exception e) {
            Log.w(TAG, "buildInitialUri: exception for path='" + path + "': " + e);
            return null;
        }
    }

    private void detachSelf() {
        try {
            getFragmentManager()
                    .beginTransaction()
                    .remove(this)
                    .commitAllowingStateLoss();
        } catch (Exception e) {
            Log.e(TAG, "detachSelf: failed: " + e);
        }
    }
}
