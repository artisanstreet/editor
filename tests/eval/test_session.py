import unittest

from src.eval import session


def result(text, refused=False):
    return dict(result=dict(isError=refused, content=[dict(type="text", text=text)]))


class Sessions(unittest.TestCase):
    def test_only_ordered_successful_readback_and_an_accurate_reply_count(self):
        case = dict(tools=["recall", "remember"], expect=dict(
            steps=[dict(name="remember", args={"name": "paper"}), dict(name="recall", has=["linen"])],
            evidence=["card"], answer=["linen"], exclude=["cotton"],
        ))
        index = dict(name="recall", arguments={})
        write = dict(name="remember", arguments={"name": "paper"})
        read = dict(name="recall", arguments={"names": ["paper"]})
        success = dict(calls=[index, write, read], reply="Linen.")
        results = [result("paper"), result("Saved"), result("Use linen for the card.")]
        self.assertIsNone(session.grade(case, success, results))
        for reply in ["cotton", "linen or cotton", ""]:
            self.assertIsNotNone(session.grade(case, dict(success, reply=reply), results))
        for calls in [[index, read, write], [read, write, read], [index] * 9]:
            data = dict(success, calls=calls)
            response = [result("linen for the card") for _ in calls]
            self.assertIsNotNone(session.grade(case, data, response))
        for replacement in [result("linen"), result("linen for a card", refused=True), {"error": {"message": "card"}}]:
            self.assertIsNotNone(session.grade(case, success, [*results[:-1], replacement]))
        self.assertIsNotNone(session.grade(case, success, [result("offline", refused=True), *results[1:]]))
        recovered = dict(success, calls=[index, write, write, read])
        self.assertIsNone(session.grade(case, recovered, [results[0], result("failed", True), *results[1:]]))

    def test_a_search_can_supply_the_requested_body_but_must_preserve_scope_and_exclusions(self):
        query = dict(name="search_memories", arguments={"query": "ink"})
        body = result("Project ink. The printer uses blue.")
        step = dict(name="recall", has=["uses blue"], lacks=["Global"])
        self.assertTrue(session.matches(step, query, body))
        self.assertFalse(session.matches(step, query, result("Project ink.")))
        self.assertFalse(session.matches(step, query, result("Global ink. The printer uses blue.")))
        self.assertFalse(session.matches(dict(step, args={"names": ["ink"]}), query, body))

    def test_the_wrong_tab_or_server_cannot_read_a_scripted_page(self):
        page = {"ok": {"tab": "t7", "outline": "Receipt"}}
        case = dict(tools=["recall", "snapshot"], extension=dict(snapshot=page))
        read = dict(server="artisan_browser", name="snapshot", arguments={"tab": "t7"})
        self.assertEqual(session.request(case, read)["browser"], page)
        wrong = [dict(read, arguments={"tab": "t8"}), dict(read, server="artisan"),
                 dict(read, name="eval"), dict(read, name="recall")]
        for call in wrong:
            self.assertIsNone(session.request(case, call))
        self.assertTrue(all("browser" not in call for call in session.requests(case, wrong)))
        self.assertEqual(len(session.requests(case, [read] * 50)), session.LIMIT)
