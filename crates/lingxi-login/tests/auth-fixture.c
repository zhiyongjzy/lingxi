/* Private Linux-PAM ABI fixture. Never installed into /etc/pam.d. */
#define _DEFAULT_SOURCE
#include <security/pam_modules.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void record(int argc, const char **argv, const char *event) {
    if (argc != 1) return;
    FILE *file = fopen(argv[0], "a");
    if (file) { fprintf(file, "%s\n", event); fclose(file); }
}
PAM_EXTERN int pam_sm_authenticate(pam_handle_t *handle, int flags, int argc, const char **argv) {
    (void)flags;
    const struct pam_conv *conversation = NULL;
    if (pam_get_item(handle, PAM_CONV, (const void **)&conversation) != PAM_SUCCESS || !conversation)
        return PAM_SYSTEM_ERR;
    const struct pam_message messages[] = {
        {PAM_PROMPT_ECHO_OFF, "Password:"},
        {PAM_PROMPT_ECHO_ON, "Visible test response:"},
        {PAM_PROMPT_ECHO_OFF, "One-time test response:"}
    };
    const struct pam_message *pointers[] = {&messages[0], &messages[1], &messages[2]};
    struct pam_response *responses = NULL;
    int result = conversation->conv(3, pointers, &responses, conversation->appdata_ptr);
    if (result != PAM_SUCCESS) return result;
    const char *expected[] = {"fixture-password", "fixture-visible", "fixture-otp"};
    for (int at = 0; at < 3; ++at) {
        if (!responses[at].resp || strcmp(responses[at].resp, expected[at])) result = PAM_AUTH_ERR;
        if (responses[at].resp) {
            explicit_bzero(responses[at].resp, strlen(responses[at].resp));
            free(responses[at].resp);
        }
    }
    free(responses);
    if (result == PAM_SUCCESS) record(argc, argv, "authenticated");
    return result;
}
PAM_EXTERN int pam_sm_setcred(pam_handle_t *h, int flags, int argc, const char **argv) {
    (void)h;
    record(argc, argv, flags & PAM_DELETE_CRED ? "delete" : "establish");
    return PAM_SUCCESS;
}
PAM_EXTERN int pam_sm_acct_mgmt(pam_handle_t *h, int flags, int argc, const char **argv) {
    (void)h; (void)flags; record(argc, argv, "account"); return PAM_SUCCESS;
}
PAM_EXTERN int pam_sm_open_session(pam_handle_t *h, int flags, int argc, const char **argv) {
    (void)h; (void)flags; record(argc, argv, "open"); return PAM_SUCCESS;
}
PAM_EXTERN int pam_sm_close_session(pam_handle_t *h, int flags, int argc, const char **argv) {
    (void)h; (void)flags; record(argc, argv, "close"); return PAM_SUCCESS;
}
