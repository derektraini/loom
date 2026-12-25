<plan empty="true"/>
<memory_index>
# Project memory
</memory_index>
<recent_conversation>
user: we need somewhere to keep sessions. can you get someone to look at it
coordinator: Started @t-0002 to compare the choices.
</recent_conversation>
<threads next="t-0003">
t-0002 | Choose where sessions are stored | Waiting on you (Which store should sessions use?) | research | pi | just now | Compared three stores on cost, restart behaviour and upkeep. Postgres is the best fit because the app already runs it.
</threads>
<event type="thread_reports">
Thread t-0002 "Choose where sessions are stored" ended its turn (needs input): Compared three stores on cost, restart behaviour and upkeep. Postgres is the best fit because the app already runs it. It asks: Which store should sessions use? Options: 1. Postgres (recommended): one new table, survives restarts, about 2 ms a read. 2. Redis: 0.3 ms a read, one more service to run, 18 dollars a month. 3. Signed cookies: no store at all, but a session cannot be revoked. The question card is open in the thread and in the Needs you queue.
</event>
