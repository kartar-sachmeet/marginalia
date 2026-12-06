// marginalia-display: puts Marginalia's frame on the reMarkable's e-ink panel.
//
// Marginalia (Rust) draws everything and writes grayscale pixels into a shared
// frame file; this program maps that file and, for each "U x y w h mode" line on
// stdin, repaints just that rectangle. The e-ink plugin (QT_QUICK_BACKEND=epaper)
// chooses the waveform itself; small black-and-white changes such as pen ink get
// its fast monochrome update.
//
// usage: marginalia-display -platform epaper <frame-file> <width> <height>
//
// Pen mode: the e-ink plugin has an EPScreenModeItem whose "mode" property sets
// the panel's screen mode for the area it covers; "Pen" is the low-latency mode
// the stock app uses for writing. The plugin ships no headers, so the item is
// created through its exported constructor and driven through Qt properties.
// Without it (other firmware), everything still works, just slower ink.
//
// MARGINALIA_DISPLAY_TRACE=1 logs, per update, how long after its command the
// repaint and the frame swap happened, to find where pen latency goes.

#include <QElapsedTimer>
#include <QFile>
#include <QGuiApplication>
#include <QImage>
#include <QPainter>
#include <QQuickPaintedItem>
#include <QQuickWindow>
#include <QSocketNotifier>
#include <QTextStream>

#include <cstdio>
#include <cstring>
#include <dlfcn.h>
#include <unistd.h>

namespace {

constexpr int kExpectedArguments = 4;
constexpr int kReadChunkBytes = 4096;

// Shared clock for the latency trace; null when tracing is off.
QElapsedTimer *traceClock = nullptr;
qint64 lastCommandMs = 0;

void trace(const char *what, const QRect &area) {
    if (!traceClock) {
        return;
    }
    const qint64 now = traceClock->elapsed();
    std::fprintf(stderr, "trace %8lld ms %-6s %4d,%4d %4dx%-4d +%lld ms\n", static_cast<long long>(now), what, area.x(), area.y(),
                 area.width(), area.height(), static_cast<long long>(now - lastCommandMs));
}

// Switches the panel's screen mode for the whole window: Pen while ink is being
// written, UI otherwise. (Resizing the mode item to follow the ink instead made
// writing visibly slower on the tablet, so the mode covers the full screen and
// only changes when ink starts or settles.)
class ScreenMode {
public:
    // EPScreenModeItem::Mode values, as reported by the plugin's meta-object.
    enum Mode { kPen = 0, kUi = 3, kContent = 4 };

    explicit ScreenMode(QQuickItem *parent) {
        static const char *kPluginPath = "/usr/lib/plugins/scenegraph/libqsgepaper.so";
        static const char *kConstructor = "_ZN16EPScreenModeItemC1EP10QQuickItem";
        // Generous storage: the real object is a QQuickItem plus a mode field.
        static constexpr size_t kItemStorageBytes = 512;
        using Constructor = void (*)(void *self, QQuickItem *parent);

        void *plugin = dlopen(kPluginPath, RTLD_NOW | RTLD_LOCAL);
        auto construct = plugin ? reinterpret_cast<Constructor>(dlsym(plugin, kConstructor)) : nullptr;
        if (!construct) {
            std::fprintf(stderr, "marginalia-display: no EPScreenModeItem (%s); ink uses default modes\n", dlerror());
            return;
        }
        void *storage = ::operator new(kItemStorageBytes);
        std::memset(storage, 0, kItemStorageBytes);
        construct(storage, parent);
        // EPScreenModeItem's first (and only) base is QQuickItem.
        item_ = static_cast<QQuickItem *>(storage);
        item_->setSize(parent->size());
        set(kUi);
    }

    void set(Mode mode) {
        if (!item_ || mode == current_) {
            return;
        }
        current_ = mode;
        item_->setProperty("mode", int(mode));
    }

private:
    QQuickItem *item_ = nullptr;  // owned by its parent item
    int current_ = -1;
};

// Shows the shared frame; repaints only the rectangle it is told changed.
class FrameItem : public QQuickPaintedItem {
public:
    FrameItem(QQuickItem *parent, const uchar *pixels, int width, int height)
        : QQuickPaintedItem(parent), frame_(pixels, width, height, width, QImage::Format_Grayscale8) {
        setRenderTarget(QQuickPaintedItem::Image);
        setOpaquePainting(true);
        setAntialiasing(false);
        setSize(QSizeF(width, height));
    }

    void paint(QPainter *painter) override {
        // The painter is clipped to the dirty rectangle; copy only that part.
        QRect area = painter->clipBoundingRect().toAlignedRect();
        if (area.isEmpty()) {
            area = frame_.rect();
        }
        painter->drawImage(area.topLeft(), frame_, area);
        trace("paint", area);
    }

private:
    QImage frame_;
};

// Reads newline-separated commands from stdin without blocking the event loop.
class CommandReader : public QObject {
public:
    CommandReader(FrameItem *item, ScreenMode *mode, QGuiApplication *app)
        : item_(item), mode_(mode), app_(app), notifier_(STDIN_FILENO, QSocketNotifier::Read) {
        connect(&notifier_, &QSocketNotifier::activated, this, [this] { readAvailable(); });
    }

private:
    void readAvailable() {
        char chunk[kReadChunkBytes];
        const ssize_t count = ::read(STDIN_FILENO, chunk, sizeof chunk);
        if (count <= 0) {  // Marginalia went away: so do we.
            app_->quit();
            return;
        }
        pending_.append(chunk, count);
        int newline;
        while ((newline = pending_.indexOf('\n')) >= 0) {
            handle(pending_.left(newline));
            pending_.remove(0, newline + 1);
        }
    }

    // "ink": pen strokes; "page": a turned book page (the plugin's mode for
    // document content); anything else: interface changes.
    static ScreenMode::Mode modeFor(const QByteArray &kind) {
        if (kind == "ink") {
            return ScreenMode::kPen;
        }
        return kind == "page" ? ScreenMode::kContent : ScreenMode::kUi;
    }

    void handle(const QByteArray &line) {
        const QList<QByteArray> parts = line.split(' ');
        if (parts.value(0) == "Q") {
            app_->quit();
        } else if (parts.value(0) == "U" && parts.size() >= 5) {
            const QRect area(parts[1].toInt(), parts[2].toInt(), parts[3].toInt(), parts[4].toInt());
            if (traceClock) {
                lastCommandMs = traceClock->elapsed();
            }
            trace(parts.value(5).constData(), area);
            mode_->set(modeFor(parts.value(5)));
            item_->update(area);
        }
    }

    FrameItem *item_;
    ScreenMode *mode_;
    QGuiApplication *app_;
    QSocketNotifier notifier_;
    QByteArray pending_;
};

}  // namespace

int main(int argc, char *argv[]) {
    QGuiApplication app(argc, argv);  // consumes "-platform epaper"
    const QStringList args = app.arguments();
    if (args.size() != kExpectedArguments) {
        std::fprintf(stderr, "usage: marginalia-display -platform epaper <frame-file> <width> <height>\n");
        return 2;
    }
    const int width = args[2].toInt();
    const int height = args[3].toInt();

    QFile frameFile(args[1]);
    if (!frameFile.open(QIODevice::ReadOnly) || frameFile.size() < qint64(width) * height) {
        std::fprintf(stderr, "marginalia-display: cannot open frame %s\n", qPrintable(args[1]));
        return 1;
    }
    const uchar *pixels = frameFile.map(0, qint64(width) * height);
    if (!pixels) {
        std::fprintf(stderr, "marginalia-display: cannot map frame\n");
        return 1;
    }

    QElapsedTimer clock;
    if (qEnvironmentVariableIsSet("MARGINALIA_DISPLAY_TRACE")) {
        clock.start();
        traceClock = &clock;
    }

    QQuickWindow window;
    QObject::connect(&window, &QQuickWindow::frameSwapped, [] { trace("swap", QRect()); });
    window.setColor(Qt::white);
    window.resize(width, height);
    window.contentItem()->setSize(QSizeF(width, height));
    FrameItem item(window.contentItem(), pixels, width, height);
    window.showFullScreen();
    ScreenMode mode(window.contentItem());

    CommandReader reader(&item, &mode, &app);
    return app.exec();
}
