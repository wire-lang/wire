// Updown  (assertions.wire)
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
    wire c_t0 = up & (c != 4'hf);
    wire c_t1 = c != 4'd0;
    wire [3:0] c_t2 = c + 4'd1;
    wire [3:0] c_t3 = c - 4'd1;
    wire c_t4 = down & c_t1;
    wire [3:0] c_t5 = 1'b0 ? c_t2 : c_t3;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= c_t0 ? (1'b1 ? c_t2 : c_t3) : c_t4 ? c_t5 : c;
        end
    end
`ifndef SYNTHESIS
    always @(posedge clk) begin
        if (!(rst)) begin
            if (c_t0 && !(1'b1 | c_t1)) $error("never below 0");
            if (!c_t0 && c_t4 && !(1'b0 | c_t1)) $error("never below 0");
            if (!c_t0 && c_t4 && !(c_t5 < 4'hf)) $error("steps down");
            if (!(~(up & down))) $error("one direction at a time");
        end
    end
`endif
    assign count = c;
    assign full = c == 4'hf;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
