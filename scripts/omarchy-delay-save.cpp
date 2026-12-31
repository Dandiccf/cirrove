// Test-only interposition in an isolated offscreen Quickshell process.
#include <QFile>
#include <QSaveFile>
#include <QThread>
#include <dlfcn.h>

bool QSaveFile::commit() {
    auto commitFile = reinterpret_cast<bool (*)(QSaveFile *)>(dlsym(RTLD_NEXT, "_ZN9QSaveFile6commitEv"));
    const auto home = qEnvironmentVariable("HOME");
    if (fileName() != home + "/.config/omarchy/shell.json")
        return commitFile(this);
    (void)QFile(home + "/saving").open(QIODevice::WriteOnly);
    QThread::msleep(qEnvironmentVariableIntValue("SAVE_MS"));
    const bool saved = commitFile(this);
    if (saved)
        (void)QFile(home + "/saved").open(QIODevice::WriteOnly);
    return saved;
}
