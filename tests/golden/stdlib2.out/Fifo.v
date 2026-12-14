// Fifo::<u<8>, 3, Sys>  (<std>/stream.wire)
`timescale 1ns / 1ns
module Fifo (
    input wire clk,
    input wire rst,
    input wire src_valid,
    input wire [7:0] src_data,
    input wire dst_ready,
    output wire src_ready,
    output wire dst_valid,
    output wire [7:0] dst_data
);
    reg [7:0] words [0:2];
    reg [1:0] words_raddr;
    reg [1:0] head;
    initial head = 2'd0;
    reg [1:0] tail;
    initial tail = 2'd0;
    reg [1:0] count;
    initial count = 2'd0;
    wire [7:0] words_rdata = words[words_raddr];
    wire pop = dst_ready & dst_valid;
    wire [1:0] head_t0 = 2'd3 - 2'd1;
    /* verilator lint_off UNSIGNED */ // may be constant
    wire [1:0] head_t1 = pop ? (head_t0 <= head ? head - head_t0 : head + 2'd1) : head;
    /* verilator lint_on UNSIGNED */ // may be constant
    wire push = src_valid & src_ready;
    always @(posedge clk) begin
        if (rst) begin
            head <= 2'd0;
            tail <= 2'd0;
            count <= 2'd0;
        end else begin
            head <= head_t1;
            /* verilator lint_off UNSIGNED */ // may be constant
            tail <= push ? (head_t0 <= tail ? tail - head_t0 : tail + 2'd1) : tail;
            /* verilator lint_on UNSIGNED */ // may be constant
            count <= push & ~pop ? count + 2'd1 : pop & ~push ? count - 2'd1 : count;
        end
    end
    always @(posedge clk) begin
        if (push ? 1'b1 : 1'b0) words[tail] <= src_data;
        words_raddr <= head_t1;
    end
    assign src_ready = count != 2'd3;
    assign dst_valid = count != 2'd0;
    assign dst_data = words_rdata;
endmodule
