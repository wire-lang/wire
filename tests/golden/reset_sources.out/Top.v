`timescale 1ns / 1ns
module Top (
    input wire fclk,
    input wire sclk,
    input wire raw,
    input wire kick,
    output wire [3:0] fast,
    output wire [3:0] slow,
    output wire [3:0] held,
    output wire fast_async,
    output wire slow_async
);
    /* verilator lint_off SYNCASYNCNET */
    wire frst;
    wire srst_n;
    reg [1:0] phase;
    initial phase = 2'd0;
    reg [3:0] h;
    initial h = 4'd0;
    wire _t7 = raw;
    wire [3:0] _t11;
    wire [3:0] _t2 = _t11;
    wire [3:0] _t13;
    wire [3:0] _t3 = _t13;
    wire _t19 = phase[1];
    wire [3:0] _t4 = h;
    wire _t12;
    wire _t5 = _t12;
    wire _t14;
    wire _t6 = _t14;
    wire _t9 = kick;
    wire [1:0] _t17 = 2'd1;
    wire [1:0] _t18 = phase + _t17;
    wire [3:0] _t20 = 4'd1;
    wire [3:0] _t21 = h + _t20;
    always @(posedge fclk or posedge frst) begin
        if (frst) begin
            phase <= 2'd0;
        end else begin
            phase <= _t18;
        end
    end
    always @(posedge fclk or posedge _t19) begin
        if (_t19) begin
            h <= 4'd0;
        end else begin
            h <= _t21;
        end
    end
    Synchronizer__D_Fast__S_Sys__STAGES_2 sync (.fclk(fclk), .raw(_t7), .rst(frst));
    Watchdog dog (.sclk(sclk), .kick(_t9), .expired(srst_n));
    Count__D_Fast f (.fclk(fclk), .frst(frst), .count(_t11), .async_reset(_t12));
    Count__D_Slow s (.sclk(sclk), .srst_n(srst_n), .count(_t13), .async_reset(_t14));
    assign fast = _t2;
    assign slow = _t3;
    assign held = _t4;
    assign fast_async = _t5;
    assign slow_async = _t6;
    /* verilator lint_on SYNCASYNCNET */
endmodule
