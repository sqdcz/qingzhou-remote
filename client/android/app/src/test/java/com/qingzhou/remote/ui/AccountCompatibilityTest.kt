package com.qingzhou.remote.ui

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AccountCompatibilityTest {
    @Test fun onlyAnExplicitSyncGrantEnablesProfilesAndSessionManagement() {
        assertTrue(hasSyncScope("devices:read profiles:sync"))
        assertTrue(hasSyncScope("profiles:sync devices:read"))
        assertFalse(hasSyncScope("devices:read"))
        assertFalse(hasSyncScope(""))
        assertFalse(hasSyncScope("devices:read other-profiles:sync profiles:sync-extra"))
    }

    @Test fun onlyRevisionConflictPromptsReviewingANewerProfile() {
        assertTrue(AccountError(409, "revision_conflict").revisionConflict)
        assertFalse(AccountError(409, "other_conflict").revisionConflict)
        assertFalse(AccountError(403, "revision_conflict").revisionConflict)
    }
}
