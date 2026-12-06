`timescale 1ns / 1ns
module Updown (
    input wire clk,
    input wire rst,
    input wire up,
    input wire down,
    output wire [3:0] count,
    output wire full
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [3:0] c;
    initial c = 4'd0;
    wire [3:0] _t2 = c;
    wire _t34 = c == 4'd15;
    wire _t3 = _t34;
    wire _t6 = c != 4'd15;
    wire _t7 = up & _t6;
    wire _t10 = c != 4'd0;
    wire _t11 = 1'd1 | _t10;
    wire [3:0] _t13 = c + 4'd1;
    wire [3:0] _t15 = c - 4'd1;
    wire [3:0] _t16 = 1'd1 ? _t13 : _t15;
    wire _t18 = c != 4'd0;
    wire _t19 = down & _t18;
    wire _t22 = c != 4'd0;
    wire _t23 = 1'd0 | _t22;
    wire [3:0] _t25 = c + 4'd1;
    wire [3:0] _t27 = c - 4'd1;
    wire [3:0] _t28 = 1'd0 ? _t25 : _t27;
    wire _t30 = _t28 < 4'd15;
    wire [3:0] _t31 = _t19 ? _t28 : c;
    wire [3:0] _t32 = _t7 ? _t16 : _t31;
    wire _t35 = up & down;
    wire _t36 = ~_t35;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= _t32;
        end
    end
`ifndef SYNTHESIS
    always @(posedge clk) begin
        if (!(rst)) begin
            if (_t7 && !_t11) $error("never below 0");
            if (!_t7 && _t19 && !_t23) $error("never below 0");
            if (!_t7 && _t19 && !_t30) $error("steps down");
            if (!_t36) $error("one direction at a time");
        end
    end
`endif
    assign count = _t2;
    assign full = _t3;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
