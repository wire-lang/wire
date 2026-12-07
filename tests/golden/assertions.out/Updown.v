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
    wire _t7 = up & (c != 4'hf);
    wire _t10 = c != 4'd0;
    wire [3:0] _t13 = c + 4'd1;
    wire [3:0] _t15 = c - 4'd1;
    wire _t19 = down & _t10;
    wire [3:0] _t28 = 1'b0 ? _t13 : _t15;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= _t7 ? (1'b1 ? _t13 : _t15) : _t19 ? _t28 : c;
        end
    end
`ifndef SYNTHESIS
    always @(posedge clk) begin
        if (!(rst)) begin
            if (_t7 && !(1'b1 | _t10)) $error("never below 0");
            if (!_t7 && _t19 && !(1'b0 | _t10)) $error("never below 0");
            if (!_t7 && _t19 && !(_t28 < 4'hf)) $error("steps down");
            if (!(~(up & down))) $error("one direction at a time");
        end
    end
`endif
    assign count = c;
    assign full = c == 4'hf;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
