import 'package:flutter_test/flutter_test.dart';
import 'package:fastfs_companion/main.dart';

void main() {
  testWidgets('FastFS Companion renders Continuity UI',
      (WidgetTester tester) async {
    await tester.pumpWidget(const FastFsCompanionApp());
    expect(find.text('FastFS Pixel 9 Companion'), findsOneWidget);
    expect(find.text('Send Photos / Files to Ubuntu'), findsOneWidget);
  });
}
